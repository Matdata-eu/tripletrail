#!/usr/bin/env python3
"""Writes input.trig, the data every upgrade fixture is made from (#431): a 20 x 20 grid of
stations with point geometries and labels, the tracks between neighbours with line geometries
and lengths, a named routing network over them, and a named graph that describes the dataset.
About 6,000 triples. Deterministic: it uses no random numbers.

    python3 input.py > input.trig
"""

N = 20
print("""@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix dct: <http://purl.org/dc/terms/> .
@prefix pgr: <http://w3id.org/tripletrail/pgr#> .
@prefix ex: <http://example.org/up/> .

ex:net a pgr:Network ;
  pgr:edgeQuery "SELECT ?id ?source ?target ?cost ?reverse_cost WHERE { ?id a <http://example.org/up/Track> ; <http://example.org/up/from> ?source ; <http://example.org/up/to> ?target ; <http://example.org/up/length> ?cost BIND(?cost AS ?reverse_cost) }" .
""")
# Stations 0.01 degree apart from (4.0, 50.0); every 7th is a "junction".
for i in range(N):
    for j in range(N):
        x, y = 4.0 + 0.01 * i, 50.0 + 0.01 * j
        kind = "Junction" if (i * N + j) % 7 == 0 else "Halt"
        print(f'ex:s{i}_{j} a ex:Station ; rdfs:label "{kind} {i} {j}"@en ; ex:row {j} ;\n'
              f'  geo:hasGeometry ex:s{i}_{j}g .\n'
              f'ex:s{i}_{j}g geo:asWKT "POINT({x:.2f} {y:.2f})"^^geo:wktLiteral .')
# Tracks to the east and to the north; lengths grow with the row so routes are unique.
for i in range(N):
    for j in range(N):
        for di, dj, d in ((1, 0, "e"), (0, 1, "n")):
            a, b = i + di, j + dj
            if a >= N or b >= N:
                continue
            length = 1000 + 10 * j + i
            print(f'ex:t{i}_{j}{d} a ex:Track ; ex:from ex:s{i}_{j} ; ex:to ex:s{a}_{b} ;\n'
                  f'  ex:length "{length}"^^xsd:double ;\n'
                  f'  geo:hasGeometry ex:t{i}_{j}{d}g .\n'
                  f'ex:t{i}_{j}{d}g geo:asWKT "LINESTRING({4.0 + 0.01 * i:.2f} {50.0 + 0.01 * j:.2f}, '
                  f'{4.0 + 0.01 * a:.2f} {50.0 + 0.01 * b:.2f})"^^geo:wktLiteral .')
print("""
ex:meta {
  ex:dataset dct:title "Upgrade fixture grid" ;
    rdfs:comment "Twenty by twenty stations for the upgrade-in-place test" ;
    dct:created "2026-11-28"^^xsd:date .
}""")
