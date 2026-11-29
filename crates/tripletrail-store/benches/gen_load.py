#!/usr/bin/env python3
"""Synthetic RINF-like N-Triples for timing a bulk load (#419).

    python3 gen_load.py 2000000 > ops.nt      # 2M operational points, 20M triples

Each operational point has a type, a label, a code, a country, a line, a kilometre (double),
a date, a geometry node with a WKT point, and a TAF/TAP code: 10 triples, about 28 dictionary
keys of which about 5 are new. Deterministic for a given count. Standard library only.
"""
import random
import sys

ERA = "http://data.europa.eu/949/"
OP = "http://example.org/rinf/op/"
GEO = "http://www.opengis.net/ont/geosparql#"
XSD = "http://www.w3.org/2001/XMLSchema#"
RDFS = "http://www.w3.org/2000/01/rdf-schema#"
TYPE = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type"
COUNTRIES = ["BE", "DE", "FR", "NL", "LU", "AT", "CH", "IT", "ES", "PL", "CZ", "DK"]


def main():
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 2_000_000
    r = random.Random(419)
    out = sys.stdout
    w = out.write
    for i in range(n):
        s = f"<{OP}{i}>"
        g = f"<{OP}{i}/geom>"
        c = COUNTRIES[i % len(COUNTRIES)]
        line = f"<{ERA}line/{c}{r.randrange(5000)}>"
        x, y = r.uniform(-5, 25), r.uniform(36, 60)
        w(
            f"{s} <{TYPE}> <{ERA}OperationalPoint> .\n"
            f'{s} <{RDFS}label> "Station {i} {c}"@en .\n'
            f'{s} <{ERA}uopid> "{c}{i:08d}" .\n'
            f"{s} <{ERA}inCountry> <http://publications.europa.eu/resource/authority/country/{c}> .\n"
            f"{s} <{ERA}lineReference> {line} .\n"
            f'{s} <{ERA}kilometer> "{r.uniform(0, 900):.3f}"^^<{XSD}double> .\n'
            f'{s} <{ERA}validityStartDate> "20{r.randrange(10, 25)}-{r.randrange(1, 13):02d}-{r.randrange(1, 29):02d}"^^<{XSD}date> .\n'
            f"{s} <{GEO}hasGeometry> {g} .\n"
            f'{g} <{GEO}asWKT> "POINT({x:.6f} {y:.6f})"^^<{GEO}wktLiteral> .\n'
            f'{s} <{ERA}tafTAPCode> "{c}{r.randrange(100000):05d}" .\n'
        )


if __name__ == "__main__":
    main()
