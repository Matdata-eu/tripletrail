"""Puts pySHACL's results in the place of Jena's, to hear a third opinion:

    python3 third.py /tmp/answers.jsonl > /tmp/third.jsonl

A case that pySHACL fails on is left out, with a line on standard error."""

import json
import logging
import re
import sys

import pyshacl
import rdflib
from rdflib import BNode, Graph, URIRef
from rdflib.namespace import SH, XSD

from cases import PREFIXES

rdflib.NORMALIZE_LITERALS = False
logging.disable(logging.CRITICAL)
NAMES = re.findall(r"@prefix (\w+): <(.*?)>", PREFIXES)


def parse(lines):
    """The graph, with the names that the case gives to blank nodes."""
    text = PREFIXES + "\n".join(line.replace("_:b", "ex:BLANK") for line in lines)
    graph = Graph()
    for triple in Graph().parse(data=text, format="turtle"):
        blank = [isinstance(t, URIRef) and "/BLANK" in t for t in triple]
        graph.add(tuple(BNode("b" + t[-1]) if b else t for t, b in zip(triple, blank)))
    return graph


def iri(i):
    short = [f"{p}:{i[len(ns):]}" for p, ns in NAMES if i.startswith(ns)]
    return short[0] if short else f"<{i}>"


def term(t):
    """As `term` in rows.rs."""
    if t is None:
        return ""
    if isinstance(t, URIRef):
        return iri(t)
    if isinstance(t, BNode):
        return f"_:{t}" if len(t) == 2 else "_"
    if t.language:
        return f'"{t}"@{t.language.lower()}'
    plain = t.datatype in (None, XSD.string)
    return f'"{t}"' if plain else f'"{t}"^^{iri(t.datatype)}'


def rows(shapes, data):
    _, report, text = pyshacl.validate(data, shacl_graph=shapes, inference="none")
    if not isinstance(report, Graph):
        raise ValueError(text)
    out = set()
    for result in report.objects(None, SH.result):
        get = lambda name: report.value(result, SH[name])
        path = get("resultPath")
        focus, value = term(get("focusNode")), term(get("value"))
        component = term(get("sourceConstraintComponent")).replace("sh:", "")
        row = [focus, "path" if isinstance(path, BNode) else term(path)]
        row += ["=" if value == focus else value, component.replace("ConstraintComponent", "")]
        out.add("\t".join([*row, term(get("resultSeverity")), term(get("sourceShape"))]))
    return sorted(out)


for line in open(sys.argv[1], encoding="utf-8"):
    case = json.loads(line)
    try:
        data = case["data"]
        case["jena"] = [rows(parse(case["shapes"]), parse(data))]
        for change in case["changes"]:
            data = [t for t in data if t not in change["remove"]] + change["add"]
            case["jena"].append(rows(parse(case["shapes"]), parse(data)))
    except Exception as e:  # pySHACL raises many kinds
        print(f"{case['id']}: {type(e).__name__}: {str(e)[:100]}", file=sys.stderr)
        continue
    print(json.dumps(case, ensure_ascii=False, separators=(",", ":")))
