# 4. Spatial queries

TripleTrail answers spatial questions in SPARQL: distances, what lies within an area, what is near
what, lengths and areas, and geometry operations. It has two sets of functions that do the same
work with different names: GeoSPARQL's `geof:` and PostGIS's `st:`. Use the ones you know.
A spatial index answers them; there is nothing to set up.

Start the server with the sample network, as in chapter 2:

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl
```

## How geometries are written

A feature (a station) points to a geometry with `geo:hasGeometry`, and the geometry holds its
shape as WKT text with `geo:asWKT`. In a query, `geo:hasGeometry/geo:asWKT` follows both at
once:

```sparql
?station geo:hasGeometry/geo:asWKT ?wkt .
```

Coordinates are longitude then latitude, in degrees (the CRS84 system), unless the literal
starts with another coordinate system's IRI. Lines are `LINESTRING(x y, x y, …)` and areas
`POLYGON((x y, …, x y))`, with the first point repeated at the end.

A geometry keeps its coordinate system. European survey data is often in ETRS89
(`http://www.opengis.net/def/crs/EPSG/0/4258`, latitude first, or `…/4937` with heights): it is
stored, answered and exported as ETRS89, and `geof:getSRID` names it, while it still compares and
measures with geometries in WGS 84 or CRS84. The two systems differ by under a metre, so
TripleTrail does not shift one to the other, but it does not relabel the one as the other either:

<!-- test: query -->
```sparql
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom:  <http://www.opengis.net/def/uom/OGC/1.0/>
SELECT ?srid ?km WHERE {
  BIND("<http://www.opengis.net/def/crs/EPSG/0/4258> POINT(50.8466 4.3528)"^^geo:wktLiteral AS ?brussels)
  BIND("POINT(4.7005 50.8814)"^^geo:wktLiteral AS ?leuven)
  BIND(geof:getSRID(?brussels) AS ?srid)
  BIND(ROUND(geof:distance(?brussels, ?leuven, uom:metre) / 1000) AS ?km)
}
```

<!-- test: output -->
```text
srid,km
http://www.opengis.net/def/crs/EPSG/0/4258,25
```

## Distance

The stations within 30 km of Brussels-Central, nearest first. `geof:distance` takes two
geometries and a unit; `uom:metre` measures on the Earth's surface (in a projected CRS, the
plane's distance, in metres whatever unit the CRS's coordinates are in):

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom:  <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?name ?km WHERE {
  ex:BXC geo:hasGeometry/geo:asWKT ?here .
  ?station a ex:Station ; rdfs:label ?name ; geo:hasGeometry/geo:asWKT ?wkt .
  BIND(geof:distance(?wkt, ?here, uom:metre) / 1000 AS ?distance)
  FILTER(?distance < 30)
  BIND(ROUND(?distance * 10) / 10 AS ?km)
}
ORDER BY ?km
```

<!-- test: output -->
```text
name,km
Brussels-Central,0
Brussels-North,1.7
Brussels-South,1.9
Mechelen,21.1
Ottignies,24.3
Leuven,25.6
```

The nearest station to a point, here the Atomium, is the first one ordered by distance:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom:  <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?name ?metres WHERE {
  ?station a ex:Station ; rdfs:label ?name ; geo:hasGeometry/geo:asWKT ?wkt .
  BIND(ROUND(geof:distance(?wkt, "POINT(4.3417 50.8949)"^^geo:wktLiteral, uom:metre)) AS ?metres)
}
ORDER BY ?metres
LIMIT 1
```

<!-- test: output -->
```text
name,metres
Brussels-North,4072
```

For the nearest one of each of many things, `LATERAL` runs a sub-select once for every row before
it. Here it finds the nearest other station of each station:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom:  <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?name ?nearest ?metres WHERE {
  ?station a ex:Station ; rdfs:label ?name ; geo:hasGeometry/geo:asWKT ?here .
  LATERAL {
    SELECT ?station ?here ?nearest ?metres WHERE {
      ?other a ex:Station ; rdfs:label ?nearest ; geo:hasGeometry/geo:asWKT ?wkt .
      FILTER(?other != ?station)
      BIND(ROUND(geof:distance(?wkt, ?here, uom:metre)) AS ?metres)
    }
    ORDER BY ?metres
    LIMIT 1
  }
}
ORDER BY ?name
LIMIT 3
```

<!-- test: output -->
```text
name,nearest,metres
Antwerp-Central,Mechelen,22611
Brussels-Central,Brussels-North,1654
Brussels-North,Brussels-Central,1654
```

The sub-select sees only the outer variables that it selects itself, here `?station` and
`?here`. Without `?here` in its `SELECT` the query still answers, with any station and no
distance. The Query page then shows a warning that names the variable to add.

The point may be in another coordinate system than the stations. `geof:distance` transforms the
second geometry into the first's system and measures there, so the Atomium given in Belgian
Lambert 72 (EPSG:31370), rounded to the metre, finds the same station. National
grids and the UTM zones measure true to within a few metres in a kilometre in their own area.
The projections of the whole world, such as Mercator (EPSG:3857, the system of web maps, and
EPSG:3395), equidistant cylindrical (EPSG:4087) and equal-area (EPSG:6933), have no true metres to
measure in: a distance in metres from a geometry in one of them is taken on the ground. The systems
of a continent are measured in their plane, which can be some percent off: 3 % in EPSG:3034 near Belgium. The `st:` functions refuse two systems instead,
as PostGIS does (the row is left out, and the Query page shows a warning that names the two
systems), and `tripletrail serve --strict-crs` makes the `geof:` ones refuse them too:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom:  <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?name ?metres WHERE {
  ?station a ex:Station ; rdfs:label ?name ; geo:hasGeometry/geo:asWKT ?wkt .
  BIND(ROUND(geof:distance(?wkt, "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(148097 176062)"^^geo:wktLiteral, uom:metre)) AS ?metres)
}
ORDER BY ?metres
LIMIT 1
```

<!-- test: output -->
```text
name,metres
Brussels-North,4073
```

## Within an area

`geof:sfWithin` keeps what lies inside an area, and `geof:sfIntersects` what touches it. The
stations in a box around Brussels:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?name WHERE {
  ?station a ex:Station ; rdfs:label ?name ; geo:hasGeometry/geo:asWKT ?wkt .
  FILTER(geof:sfWithin(?wkt,
    "POLYGON((4.2 50.75, 4.8 50.75, 4.8 51.05, 4.2 51.05, 4.2 50.75))"^^geo:wktLiteral))
}
ORDER BY ?name
```

<!-- test: output -->
```text
name
Brussels-Central
Brussels-North
Brussels-South
Leuven
Mechelen
```

Sections are lines, so ask which of them cross the box, even when they end outside it:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
SELECT ?section ?line WHERE {
  ?section a ex:Section ; ex:line ?line ; geo:hasGeometry/geo:asWKT ?wkt .
  FILTER(geof:sfIntersects(?wkt,
    "POLYGON((4.2 50.75, 4.8 50.75, 4.8 51.05, 4.2 51.05, 4.2 50.75))"^^geo:wktLiteral))
}
ORDER BY ?section
```

<!-- test: output -->
```text
section,line
https://example.org/rail#S01,0
https://example.org/rail#S02,0
https://example.org/rail#S03,25
https://example.org/rail#S04,25
https://example.org/rail#S05,36
https://example.org/rail#S06,53
https://example.org/rail#S07,2
https://example.org/rail#S08,50A
https://example.org/rail#S09,161
```

## What is near what

A spatial join compares two sets of geometries. The pairs of stations less than 2.5 km apart
(`?a < ?b` keeps each pair once):

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom:  <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?a ?b ?metres WHERE {
  ?s1 a ex:Station ; rdfs:label ?a ; geo:hasGeometry/geo:asWKT ?p .
  ?s2 a ex:Station ; rdfs:label ?b ; geo:hasGeometry/geo:asWKT ?q .
  FILTER(?a < ?b)
  FILTER(geof:distance(?p, ?q, uom:metre) < 2500)
  BIND(ROUND(geof:distance(?p, ?q, uom:metre)) AS ?metres)
}
ORDER BY ?metres
```

<!-- test: output -->
```text
a,b,metres
Brussels-Central,Brussels-North,1654
Brussels-Central,Brussels-South,1880
```

To count what is near each one, zeros included, put the second set and the filter in an
`OPTIONAL`. The other stations within 2.5 km of each station:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom:  <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?name (COUNT(?other) AS ?near) WHERE {
  ?station a ex:Station ; rdfs:label ?name ; geo:hasGeometry/geo:asWKT ?p .
  OPTIONAL {
    ?other a ex:Station ; geo:hasGeometry/geo:asWKT ?q .
    FILTER(geof:distance(?p, ?q, uom:metre) < 2500 && ?other != ?station)
  }
}
GROUP BY ?name
ORDER BY DESC(?near) ?name
LIMIT 5
```

<!-- test: output -->
```text
name,near
Brussels-Central,2
Brussels-North,1
Brussels-South,1
Antwerp-Central,0
Ghent-Sint-Pieters,0
```

`FILTER EXISTS { … }` with the same pattern keeps the stations that have another one nearby, and
`FILTER NOT EXISTS { … }` those that have none.

The spatial index turns such a filter, also inside `OPTIONAL`, `EXISTS` and `NOT EXISTS`, into a
search of the index rather than a comparison of
every pair, so the same query stays fast on millions of geometries. It does so too when a
`BIND` computes the distance and the `FILTER` compares it
(`BIND(geof:distance(?p, ?q, uom:metre) AS ?d) FILTER(?d < 2500)`), or when the bound, the unit
or the point comes from a `BIND` of a constant or a `VALUES` block of one row
(`VALUES ?max { 2500 } FILTER(geof:distance(?p, ?q, uom:metre) < ?max)`). A distance changed
before it is compared, such as `geof:distance(...) / 1000 AS ?km` then `?km < 30`, is not
recognised: compare the distance itself. A computed geometry, such as
`geof:buffer(?track, 500, uom:metre)` or `st:ST_Centroid(?building)`, searches the index too, in a
filter such as `geof:sfWithin(?p, geof:buffer(?track, 500, uom:metre))` or through a `BIND`. So does
one that a sub-select computes or a service such as `st:ST_SquareGrid` gives, up to 10,000 of them.

Some filters are still compared pair by pair, which takes long on two large sets:

- a relation that most pairs have (`geof:sfDisjoint`), or a test under `||` or `!`;
- a computed geometry whose `BIND` is inside an `OPTIONAL` (write the call in the filter instead);
- more than 10,000 computed geometries of a class that also has a `UNION`, an `OPTIONAL`, a `MINUS`
  or another `BIND`, such as `BIND(?width / 2 AS ?half)` (write such a `BIND` last in the group);
- more than 10,000 geometries computed by a sub-select (compute them outside it instead).

The index is built the first time a query needs it (or at start, on a server) and saved with
the dataset each time its writes are written into a new checkpoint. A server that starts again
on an unchanged dataset opens the saved index instead of building it, so its first spatial
query is answered at once, and the index stays in the operating system's page cache rather
than in the server's memory.

## Measure

Some GeoSPARQL properties are computed from the geometry rather than stored:
`geo:hasMetricLength` is the length of a line in metres. Compare it with the length the data
states, to find sections whose figures look wrong:

<!-- test: query -->
```sparql
PREFIX ex:  <https://example.org/rail#>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
SELECT ?section ?stated ?measured WHERE {
  ?section a ex:Section ; ex:lengthKm ?stated ; geo:hasGeometry ?geometry .
  ?geometry geo:hasMetricLength ?metres .
  BIND(ROUND(?metres / 1000) AS ?measured)
  FILTER(ABS(?stated - ?measured) >= 5)
}
ORDER BY ?section
```

<!-- test: output -->
```text
section,stated,measured
https://example.org/rail#S05,30,25
https://example.org/rail#S08,55,49
https://example.org/rail#S09,30,24
https://example.org/rail#S11,60,53
https://example.org/rail#S12,60,54
```

They differ because the sample's sections are straight lines between stations, while the
stated lengths follow the real tracks.

`st:ST_Union` with one argument joins the geometries of a group into one, as in PostGIS. The area
within 5 km of a station, where the circles that overlap count once, in square kilometres:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX st:   <http://w3id.org/tripletrail/st#>
PREFIX uom:  <http://www.opengis.net/def/uom/OGC/1.0/>
SELECT (COUNT(?station) AS ?stations)
       (ROUND(geof:metricArea(st:ST_Union(?around)) / 1000000) AS ?km2) WHERE {
  ?station a ex:Station ; geo:hasGeometry/geo:asWKT ?wkt .
  BIND(geof:buffer(?wkt, 5000, uom:metre) AS ?around)
}
```

<!-- test: output -->
```text
stations,km2
10,659
```

With two geometries, `st:ST_Union(?a, ?b)` is their union in each row. A call with a number of
arguments that a function does not take has no value, and the server's log says how many it takes.

A client that binds variables instead of writing values into the query, as RDF4J's and
GraphDB's clients do with `$name` parameters, gets the same computed properties and relations.
The measured length of one section:

<!-- test: run -->
```sh
curl -s http://localhost:7878/repositories/ds -H 'Accept: text/csv' \
  --data-urlencode 'query=PREFIX geo: <http://www.opengis.net/ont/geosparql#>
    SELECT ?section (ROUND(?metres) AS ?m) WHERE {
      ?section geo:hasGeometry ?g . ?g geo:hasMetricLength ?metres }' \
  --data-urlencode '$section=<https://example.org/rail#S05>'
```

<!-- test: output -->
```text
section,m
https://example.org/rail#S05,25112
```

## PostGIS functions

The `st:` functions have PostGIS's names and arguments, but for some optional ones
([the list](../spatial.md#differences-from-postgis)). A call with a number of arguments that a
function does not take has no value, and the Query page says so above the results. The point halfway
along the Leuven–Liège section, and the same point as GeoJSON for a web map:

<!-- test: query -->
```sparql
PREFIX ex:  <https://example.org/rail#>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX st:  <http://w3id.org/tripletrail/st#>
SELECT ?middle ?geojson WHERE {
  ex:S07 geo:hasGeometry/geo:asWKT ?wkt .
  BIND(st:ST_LineInterpolatePoint(?wkt, 0.5) AS ?point)
  BIND(st:ST_AsText(?point) AS ?middle)
  BIND(st:ST_AsGeoJSON(?point) AS ?geojson)
}
```

<!-- test: output -->
```text
middle,geojson
POINT(5.14125 50.7529),"{""type"":""Point"",""coordinates"":[5.14125,50.7529]}"
```

`ST_AsText` and `ST_AsGeoJSON` take the number of decimals too, which keeps the answer of a web map
small:

<!-- test: query -->
```sparql
PREFIX ex:  <https://example.org/rail#>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX st:  <http://w3id.org/tripletrail/st#>
SELECT ?middle ?geojson WHERE {
  ex:S07 geo:hasGeometry/geo:asWKT ?wkt .
  BIND(st:ST_LineInterpolatePoint(?wkt, 0.5) AS ?point)
  BIND(st:ST_AsText(?point, 2) AS ?middle)
  BIND(st:ST_AsGeoJSON(?point, 3) AS ?geojson)
}
```

<!-- test: output -->
```text
middle,geojson
POINT(5.14 50.75),"{""type"":""Point"",""coordinates"":[5.141,50.753]}"
```

Projected coordinate systems work too: `st:ST_Transform(?wkt, 25831)` gives UTM zone 31N
metres, and `geof:transform` takes the system's IRI. Besides WGS 84, Web Mercator, the UTM zones
and ETRS89-LAEA, TripleTrail knows 65 national grids, with their datum shifts: Belgian Lambert 72
and 2008 (31370, 3812), Lambert-93, RD New, Gauss-Krüger, LV95, the British National Grid and
more (the list is in [the spatial reference](../spatial.md#jena-spatialf)), and most other projected
coordinate systems of the EPSG registry by their code. A geometry in a system it does not know has no
length or area in metres, and heights are copied, not transformed: the Query page shows a warning
for both. The midpoint above in
Belgian Lambert 72 and 2008, rounded to the centimetre:

<!-- test: query -->
```sparql
PREFIX ex:  <https://example.org/rail#>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX st:  <http://w3id.org/tripletrail/st#>
SELECT ?lambert72 ?lambert2008 WHERE {
  ex:S07 geo:hasGeometry/geo:asWKT ?wkt .
  BIND(st:ST_LineInterpolatePoint(?wkt, 0.5) AS ?point)
  BIND(st:ST_AsText(st:ST_SnapToGrid(st:ST_Transform(?point, 31370), 0.01)) AS ?lambert72)
  BIND(st:ST_AsText(st:ST_SnapToGrid(st:ST_Transform(?point, 3812), 0.01)) AS ?lambert2008)
}
```

<!-- test: output -->
```text
lambert72,lambert2008
POINT(204511.41 160549.48),POINT(704511.84 660556.36)
```

Coordinates in a national grid are good to about a metre where the grid's datum is not ETRS89
(Amersfoort for RD New, for one): TripleTrail shifts them with the EPSG's 7-parameter
transformation, as PROJ does without its grid files.

Belgian Lambert 72 is better: TripleTrail has the grid the Belgian institute (NGI) publishes
for BD72 built in, PROJ's copy `be_ign_bd72lb72_etrs89lb08.tif` ("(c)2014-2016 Grid created by
Nicolas SIMON", under CC BY 4.0), so its coordinates are good to about a centimetre instead of 10
to 30. To use your own copy of the grid (or NGI's `bd72lb72_etrs89lb08.gsb`), or `none` for the
7-parameter shift, start the server with `--bd72-grid`:

```sh
tripletrail serve --location data --bd72-grid none
```

Other commands, and the Python package, read `TRIPLETRAIL_BD72_GRID`.

A dataset on disk keeps the boxes it derives from projected coordinates, and its spatial index,
with a note of the transformations that built them: the version of TripleTrail's conversions
and, when it holds Lambert 72 geometries, the grid in use. Opened with other transformations,
with or without the grid or after an upgrade that changes a conversion, it builds them again,
says so on standard error, and answers as a fresh load would. A dataset with no Lambert 72
geometry keeps them whatever the grid. `tripletrail disk-usage` shows the note; this network has
no Lambert 72 geometry:

<!-- test: run -->
```sh
tripletrail load --location data --dataset stamped network.ttl
tripletrail disk-usage --location data --dataset stamped
```

<!-- test: output contains -->
```text
transformations: this build has version 2, BD72 grid 488fb079
  lon/lat boxes built with version 2, no BD72 geometry: current
```

## Kilometres along a line

A railway gives places by kilometre along a line, not by coordinates. These `tt:` functions
(`http://w3id.org/tripletrail/fn#`) go between the two. A position along a line is a number
from 0 at its start to 1 at its end, and a **kilometre table** says which kilometre is where: a
string of `position:km` anchors, interpolated in between. Leuven–Liège (S07) runs from kilometre
30 to 94 of its line here, so its table is `"0:30.0 1:94.0"`. In real data the table is a
property of the section, or the line carries the kilometres as M ordinates, and the table
argument is left out.

Where along S07 is a point, and at which kilometre:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX st:   <http://w3id.org/tripletrail/st#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?postgis ?rail ?km WHERE {
  ex:S07 geo:hasGeometry/geo:asWKT ?wkt .
  BIND("POINT(5.0 50.8)"^^geo:wktLiteral AS ?point)
  BIND(ROUND(st:ST_LineLocatePoint(?wkt, ?point) * 1000) / 1000 AS ?postgis)
  BIND(tt:intrinsicAt(?wkt, ?point) AS ?at)
  BIND(ROUND(?at * 1000) / 1000 AS ?rail)
  BIND(ROUND(tt:kmAt(?wkt, ?at, "0:30.0 1:94.0") * 10) / 10 AS ?km)
}
```

<!-- test: output -->
```text
postgis,rail,km
0.333,0.331,51.2
```

`st:ST_LineLocatePoint` is PostGIS's, and measures in degrees as PostGIS does on a geometry.
`tt:intrinsicAt` measures along the Earth, so its position matches the metres, and the
kilometre comes from that. Only the `st:` names work: PostGIS's own IRIs, such as
`<http://postgis.net/ST_LineLocatePoint>`, are unknown functions: their value is unbound,
and the server's log names them.

The other way, the point at kilometre 50. `tt:intrinsicAtKm` gives its position,
`tt:locate` the point there, and `st:ST_LineInterpolatePoint` the same point (on a line of two
vertices, degrees and metres agree):

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX st:   <http://w3id.org/tripletrail/st#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?at ?point ?postgis WHERE {
  ex:S07 geo:hasGeometry/geo:asWKT ?wkt .
  BIND(tt:intrinsicAtKm(?wkt, 50, "0:30.0 1:94.0") AS ?i)
  BIND(ROUND(?i * 1000) / 1000 AS ?at)
  BIND(st:ST_AsText(st:ST_ReducePrecision(tt:locate(?wkt, ?i), 0.0001)) AS ?point)
  BIND(st:ST_AsText(st:ST_ReducePrecision(st:ST_LineInterpolatePoint(?wkt, ?i), 0.0001)) AS ?postgis)
}
```

<!-- test: output -->
```text
at,point,postgis
0.313,POINT(4.9817 50.8011),POINT(4.9817 50.8011)
```

The piece of the line between two kilometres, such as a speed restriction from kilometre 40 to
45, is `tt:geomBetweenKm`. `st:ST_LineSubstring` cuts between two positions instead:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX st:   <http://w3id.org/tripletrail/st#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?restriction ?metres ?quarter WHERE {
  ex:S07 geo:hasGeometry/geo:asWKT ?wkt .
  BIND(tt:geomBetweenKm(?wkt, 40, 45, "0:30.0 1:94.0") AS ?piece)
  BIND(st:ST_AsText(st:ST_ReducePrecision(?piece, 0.0001)) AS ?restriction)
  BIND(ROUND(geof:metricLength(?piece)) AS ?metres)
  BIND(st:ST_AsText(st:ST_ReducePrecision(st:ST_LineSubstring(?wkt, 0.25, 0.5), 0.0001)) AS ?quarter)
}
```

<!-- test: output -->
```text
restriction,metres,quarter
"LINESTRING(4.8488 50.8412,4.9152 50.8211)",5188,"LINESTRING(4.9285 50.8171,5.1412 50.7529)"
```

Five kilometres of the table are 5,188 m on the map. The section's line is 66.5 km long, and its
table spreads 64 kilometres over it. Kilometre posts are rarely exactly a kilometre apart, which
is why the table, not the length, decides.

A restriction often covers several sections. `tt:geomBetweenKm` then gives each section its own
part, and no value where the range does not touch the section. This one, from kilometre 90 to
120, begins on a section that ends at kilometre 94:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX st:   <http://w3id.org/tripletrail/st#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?part WHERE {
  ex:S07 geo:hasGeometry/geo:asWKT ?wkt .
  BIND(st:ST_AsText(st:ST_ReducePrecision(tt:geomBetweenKm(?wkt, 90, 120, "0:30.0 1:94.0"), 0.0001)) AS ?part)
}
```

<!-- test: output -->
```text
part
"LINESTRING(5.5135 50.6406,5.5667 50.6245)"
```

A table can have more anchors, and a jump where the kilometres restart. `tt:offsetGeom` moves a
piece of line to one side, for a track beside its line. All of them, with jumps and overlaps,
are in [linear referencing](../spatial.md#linear-referencing).

## On the map

Two places in the web UI draw geometries:

- On the **Query** page, a query that returns WKT literals has a **Geo** tab in its results.
  Run the distance query above with `?wkt` added to the `SELECT`.
- The **Map** page (<http://localhost:7878/$/ui/map/ds>) shows the whole dataset: a layer per
  class with a geometry, filters for their values, and a panel describing what you click.

## A feature in several coordinate systems

A feature can have more than one geometry, each in its own coordinate system: the surveyed
original, and copies made from it for maps and the web. GeoSPARQL 1.1 models each as a
`geo:Geometry` of its own, with its accuracy, and marks the one to use by default with
`geo:hasDefaultGeometry`. Here a signal surveyed to 2 cm in Belgian Lambert 2008
(EPSG:3812):

<!-- test: update -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX xsd:  <http://www.w3.org/2001/XMLSchema#>
INSERT DATA {
  ex:SIG1 a ex:Signal ; rdfs:label "Signal BXC-1" ;
    geo:hasGeometry ex:SIG1-survey ;
    geo:hasDefaultGeometry ex:SIG1-survey .
  ex:SIG1-survey a geo:Geometry ;
    geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/3812> POINT(649180.00 670580.00)"^^geo:wktLiteral ;
    geo:hasMetricSpatialAccuracy "0.02"^^xsd:double .
}
```

A copy in longitude and latitude (CRS84) is made from it with `geof:transform`, and
`prov:wasDerivedFrom` says where it came from, so it can be made again when the survey changes:

<!-- test: update -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX prov: <http://www.w3.org/ns/prov#>
PREFIX xsd:  <http://www.w3.org/2001/XMLSchema#>
INSERT {
  ex:SIG1 geo:hasGeometry ex:SIG1-map .
  ex:SIG1-map a geo:Geometry ;
    geo:asWKT ?map ;
    geo:hasMetricSpatialAccuracy "0.5"^^xsd:double ;
    prov:wasDerivedFrom ex:SIG1-survey .
} WHERE {
  ex:SIG1-survey geo:asWKT ?survey .
  BIND(geof:transform(?survey, <http://www.opengis.net/def/crs/OGC/1.3/CRS84>) AS ?map)
}
```

The signal's geometries, with their systems:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX prov: <http://www.w3.org/ns/prov#>
SELECT ?geometry ?crs ?accuracy ?default ?from WHERE {
  ex:SIG1 geo:hasGeometry ?geometry .
  ?geometry geo:asWKT ?wkt ; geo:hasMetricSpatialAccuracy ?accuracy .
  OPTIONAL { ?geometry prov:wasDerivedFrom ?from }
  BIND(geof:getSRID(?wkt) AS ?crs)
  BIND(EXISTS { ex:SIG1 geo:hasDefaultGeometry ?geometry } AS ?default)
}
ORDER BY ?accuracy
```

<!-- test: output -->
```text
geometry,crs,accuracy,default,from
https://example.org/rail#SIG1-survey,http://www.opengis.net/def/crs/EPSG/0/3812,0.02,true,
https://example.org/rail#SIG1-map,http://www.opengis.net/def/crs/OGC/1.3/CRS84,0.5,false,https://example.org/rail#SIG1-survey
```

`geo:hasGeometry/geo:asWKT` now finds the signal twice, once per geometry. Follow
`geo:hasDefaultGeometry/geo:asWKT` when a query wants one answer per feature. The geometries do
not need to be in the stations' system: the `geof:` functions transform the second geometry into
the first's system (see [Distance](#distance)), so the surveyed point measures to the stations
as it is:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom:  <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?name ?metres WHERE {
  ex:SIG1 geo:hasDefaultGeometry/geo:asWKT ?here .
  ?station a ex:Station ; rdfs:label ?name ; geo:hasGeometry/geo:asWKT ?wkt .
  BIND(ROUND(geof:distance(?here, ?wkt, uom:metre)) AS ?metres)
}
ORDER BY ?metres
LIMIT 2
```

<!-- test: output -->
```text
name,metres
Brussels-Central,3
Brussels-North,1651
```

The `st:` functions refuse two systems in one call, as PostGIS does, and `tripletrail serve
--strict-crs` makes the `geof:` ones refuse them too. A query that mixes systems then drops the
rows that mix them, so transform one side first (`geof:transform`, `st:ST_Transform`). The
Query page shows a warning above such an answer, `tripletrail query` writes it to standard error,
and Python gives it as a `UserWarning`.

### A feature without a default geometry

The relation properties and the computed properties (`geo:sfWithin`, `geo:hasMetricArea`, …)
read a feature through its default geometry. When it has none, a relation holds when it holds
for any of the feature's geometries, and the feature is answered once. A computed property needs
one geometry, so TripleTrail picks one: a source geometry before one with `prov:wasDerivedFrom`,
then the smaller `geo:hasMetricSpatialAccuracy`, then the one with the most coordinates, then by
the text of its literal. Here a platform kept in Lambert 2008 and, derived from it, in CRS84,
with no default geometry:

<!-- test: update -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX prov: <http://www.w3.org/ns/prov#>
INSERT {
  ex:PF1 a ex:Platform ; geo:hasGeometry ex:PF1-survey , ex:PF1-map .
  ex:PF1-survey geo:asWKT ?survey .
  ex:PF1-map geo:asWKT ?map ; prov:wasDerivedFrom ex:PF1-survey .
} WHERE {
  BIND("<http://www.opengis.net/def/crs/EPSG/0/3812> POLYGON((649100 670500, 649300 670500, 649300 670520, 649100 670520, 649100 670500))"^^geo:wktLiteral AS ?survey)
  BIND(geof:transform(?survey, <http://www.opengis.net/def/crs/OGC/1.3/CRS84>) AS ?map)
}
```

Its area is one value, from the surveyed polygon:

<!-- test: query -->
```sparql
PREFIX ex:  <https://example.org/rail#>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
SELECT ?platform (ROUND(?area) AS ?m2) WHERE { ?platform a ex:Platform ; geo:hasMetricArea ?area }
```

<!-- test: output -->
```text
platform,m2
https://example.org/rail#PF1,4000
```

Give a feature a default geometry when the choice matters; the order above only decides between
geometries that describe the same place.

### Which system to keep

Keep the surveyed original as the default geometry, in the system it was measured in: a
national grid such as Lambert 2008 or Lambert 72, UTM on ETRS89 (EPSG:25831 and its
neighbours), or ETRS89 itself (EPSG:4258). These are fixed to the European plate, so a
coordinate stays on the same rail for decades. WGS 84 is fixed to the Earth as a whole, and
Europe moves in it by about 2.5 cm a year, so the same rail has drifted by over 80 cm in WGS 84
since 1989. A map does not see the difference; an archive of measurements does. Make the CRS84
copies from the original, mark them `prov:wasDerivedFrom`, and make them again rather than editing
them.

TripleTrail keeps every geometry in the system it was written in. It does not shift ETRS89 to
WGS 84 (see [How geometries are written](#how-geometries-are-written)), so a copy in CRS84 made
from ETRS89 data is ETRS89 coordinates in longitude and latitude order, which is what web maps
draw. Every supported system is in [spatial functions](../spatial.md).

## Exchange with GeoParquet

GeoParquet is how DuckDB, GeoPandas, QGIS and GDAL exchange features. `tripletrail export`
writes the results of a `SELECT` as a GeoParquet file: one column per variable, and the
geometries in a geometry column that carries its coordinate system. A column has one system, so
geometries in several systems either become one column per system, with `--split-crs`, or are
transformed to one, with `--crs EPSG:31370`. Here Antwerp and Ghent are in Lambert 72 and the
other stations in longitude and latitude:

<!-- test: run -->
```sh
tripletrail export --data network.ttl --split-crs stations.parquet --query '
  PREFIX ex:   <https://example.org/rail#>
  PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
  PREFIX st:   <http://w3id.org/tripletrail/st#>
  SELECT ?code ?geometry WHERE {
    ?station a ex:Station ; ex:code ?code ; geo:hasGeometry/geo:asWKT ?wkt .
    BIND(IF(?code IN ("ANT", "GNT"), st:ST_SnapToGrid(st:ST_Transform(?wkt, 31370), 1), ?wkt)
         AS ?geometry)
  }'
```

<!-- test: output contains -->
```text
10 rows, geometry columns: geometry_crs84, geometry_epsg31370
```

A line of one point or a ring of fewer than four, with which GeoPandas and QGIS cannot open the
file, is left empty, and a warning names its row.

The file is GeoParquet 2.0: each geometry column has Parquet's own `GEOMETRY` type with its
system (`EPSG:31370` here), which DuckDB and other readers take as the column's type, and the
`geo` metadata GeoParquet 1.x readers use. Loading it gives each geometry back in its own
system, under `geo:hasGeometry`, and the other columns as `urn:x-tripletrail:column:<name>`
(`load --predicate-prefix` and `--subject` choose the IRIs):

<!-- test: run -->
```sh
tripletrail query --data stations.parquet --format csv --query '
  PREFIX geo: <http://www.opengis.net/ont/geosparql#>
  SELECT ?code ?wkt WHERE {
    ?f <urn:x-tripletrail:column:code> ?code ; geo:hasGeometry/geo:asWKT ?wkt
    FILTER(?code IN ("ANT", "BXC"))
  } ORDER BY ?code'
```

<!-- test: output contains -->
```text
code,wkt
ANT,<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(153657 211918)
BXC,POINT(4.3571 50.8456)
```

A file whose geometry column has no system (GeoParquet's `crs: null`) is loaded with the
geometries tagged `<http://www.opengis.net/def/crs/OGC/0/unknown>`, not as longitude and
latitude, and `load` warns. See [GeoParquet](../geoparquet.md) for the options.

From Python, `Engine.export_geoparquet` and `Engine.load_geoparquet` do the same, for GeoPandas
for example:

```python
import geopandas
from tripletrail import Engine

e = Engine()
e.load(path="network.ttl")
e.export_geoparquet("""
    PREFIX ex: <https://example.org/rail#>
    PREFIX geo: <http://www.opengis.net/ont/geosparql#>
    SELECT ?code ?geometry WHERE {
      ?station a ex:Station ; ex:code ?code ; geo:hasGeometry/geo:asWKT ?geometry }""",
    "stations.parquet")
stations = geopandas.read_parquet("stations.parquet")
```

The [Python package's README](../../python/README.md#geoparquet-and-geopandas) lists their options.

## What you learnt

- Geometries are WKT literals reached with `geo:hasGeometry/geo:asWKT`.
- `geof:distance`, `geof:sfWithin` and `geof:sfIntersects` filter by distance and area, and a
  spatial index answers them.
- `geo:hasMetricLength` and the other computed properties measure, and `st:` has PostGIS's
  functions.
- `tt:intrinsicAt`, `tt:kmAt`, `tt:intrinsicAtKm`, `tt:locate` and `tt:geomBetweenKm`
  go between points and kilometres along a line, with a kilometre table.
- A feature can keep a geometry per coordinate system: the surveyed original as
  `geo:hasDefaultGeometry`, and copies made with `geof:transform` and marked
  `prov:wasDerivedFrom`.
- `tripletrail export` writes GeoParquet, one geometry column per system with `--split-crs`, and
  `load` reads it back.

Every function, with what it supports, is in [spatial functions](../spatial.md) and the
[function matrix](../function-matrix.md).

Next: [routing over a network](05-routing.md).
