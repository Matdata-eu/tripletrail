"""The package's types (#2042): the stub says what the compiled module has, and a program that uses
the package passes `mypy --strict`. Both read the installed package, not the source folder."""

import subprocess
import sys
from importlib.resources import files

import pytest

pytest.importorskip("mypy")
pytest.importorskip("rdflib")

PROGRAM = '''
from typing import List

import rdflib

import tripletrail as ox
from tripletrail import Engine, connect
from tripletrail.rdflib import TripleTrailStore
from tripletrail.remote import RemoteDataset, Workspace


def local(path: str) -> List[str]:
    engine = Engine()
    engine.load(path=path, to_graph=ox.NamedNode("http://example.com/g"))
    engine.load("<http://example.com/s> a <http://example.com/C> .", ox.RdfFormat.TURTLE)
    counts = engine.update("INSERT DATA { <http://example.com/s> <http://example.com/p> 1 }")
    added: int = counts["added"] if counts is not None else 0
    rows = engine.query("SELECT ?s WHERE { ?s ?p ?o }", timeout=added + 1.5)
    assert isinstance(rows, ox.QuerySolutions)
    names: List[str] = [row["s"].value for row in rows]
    triples = engine.query("CONSTRUCT WHERE { ?s ?p ?o }")
    assert isinstance(triples, ox.QueryTriples)
    names += [t.predicate.value for t in triples]
    for quad in engine.quads_for_pattern(None, None, None, None):
        names.append(quad.predicate.value)
    data: bytes = engine.dump(format=ox.RdfFormat.N_QUADS)
    engine.dump("copy.nq", ox.RdfFormat.N_QUADS)
    names.append(data.decode())
    return names


def remote(url: str) -> bytes:
    dataset: RemoteDataset = connect(url, dataset="ds", token="t")
    dataset.update("CLEAR DEFAULT", timeout=5)
    workspace: Workspace = connect(url, "w1", create=True)
    report = workspace.validate()
    if not report.conforms:
        print([r["focus_node"] for r in report.results])
    return dataset.dump(format=ox.RdfFormat.N_QUADS)


def with_rdflib(engine: Engine) -> int:
    return len(rdflib.Dataset(store=TripleTrailStore(store=engine)))
'''


def run(module, *args, cwd):
    # Elsewhere than python/, where `tripletrail` would be the source folder.
    return subprocess.run(
        [sys.executable, "-m", module, *args], cwd=cwd, capture_output=True, text=True
    )


def test_the_package_says_it_is_typed():
    package = files("tripletrail")
    assert package.joinpath("py.typed").is_file()
    assert package.joinpath("_tripletrail.pyi").is_file()


def test_the_stub_and_the_module_are_the_same(tmp_path):
    done = run("mypy.stubtest", "tripletrail._tripletrail", cwd=tmp_path)
    assert done.returncode == 0, done.stdout + done.stderr


def test_a_typed_program_passes_strictly(tmp_path):
    (tmp_path / "program.py").write_text(PROGRAM)
    done = run("mypy", "--strict", "program.py", cwd=tmp_path)
    assert done.returncode == 0, done.stdout + done.stderr


def test_the_package_itself_passes_strictly(tmp_path):
    done = run("mypy", "--strict", "-p", "tripletrail", cwd=tmp_path)
    assert done.returncode == 0, done.stdout + done.stderr


@pytest.mark.parametrize(
    "wrong",
    [
        "Engine().lood(path='x.ttl')",
        "Engine().query('ASK {}', timeout='5')",
        "Engine().result_cache_stats()['hitz']",
        "connect('http://localhost', dataset='ds').write_file('data/a.ttl', '')",
    ],
)
def test_a_mistake_is_found(tmp_path, wrong):
    (tmp_path / "program.py").write_text(f"from tripletrail import Engine, connect\n\n{wrong}\n")
    done = run("mypy", "--strict", "program.py", cwd=tmp_path)
    assert done.returncode == 1 and "program.py:3: error" in done.stdout, done.stdout + done.stderr
