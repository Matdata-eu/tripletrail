# 2. Your first dataset and query

In this chapter you start a server with the sample network, look at it in the web UI, and ask
it questions in SPARQL, from the browser and from the command line.

## Get the sample data

The sample network is [`data/network.ttl`](data/network.ttl) in this folder of the repository.
Copy it to a folder of your own and open a terminal there. If you did not clone the
repository, download it:

```sh
curl -LO https://raw.githubusercontent.com/Matdata-eu/tripletrail/main/docs/guide/data/network.ttl
```

It is [Turtle](https://www.w3.org/TR/turtle/), the most readable way to write RDF. Each
statement is a triple: a subject, a property and a value. A station and a section look like
this:

```turtle
ex:BXC a ex:Station ; rdfs:label "Brussels-Central" ; ex:code "BXC" ;
  geo:hasGeometry [ geo:asWKT "POINT(4.3571 50.8456)"^^geo:wktLiteral ] .

ex:S03 a ex:Section ; ex:line "25" ; ex:from ex:BXN ; ex:to ex:MEC ;
  ex:lengthKm 20 ; ex:maxSpeed 160 ; ex:electrified true ;
  geo:hasGeometry [ geo:asWKT "LINESTRING(4.3606 50.8603, 4.4828 51.0177)"^^geo:wktLiteral ] .
```

`a` means "is a" (`rdf:type`), `;` starts another statement about the same subject, and the
`[ … ]` is a geometry node of its own. Geometries are written as WKT text with longitude first,
as [GeoSPARQL](https://docs.ogc.org/is/22-047r1/22-047r1.html) does.

## Start the server

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl
```

The server loads the file into a dataset named `ds`, kept in memory, and listens on
<http://localhost:7878>. It runs until you stop it with Ctrl+C. Leave it running and open a
second terminal for the commands below.

## Look around in the web UI

Open <http://localhost:7878/> in a browser. On the first visit a short tour of the server opens
on the **Datasets** page; close it, or page through it. It is the only one: the **Query** page's
editor, MatGUI, keeps its own tour in its help menu.

The top bar holds a tab for each page. When the window is too narrow for all of them, the
last ones go into a **More** menu at the end of the row; when you are on one of those pages, the
menu's button carries its name. The book button near the right end of the bar opens this guide
in a new tab, at the section that shows the page you are on.

- **Datasets** lists `ds` with its number of triples.
- **Query** is where you write SPARQL. Results show as a table, and the **Geo** tab of the
  results draws the geometries they hold.
- **Map** shows the whole dataset on OpenStreetMap: a layer for the stations and one for the
  sections. Click a station to read everything known about it.

Each row of the Datasets table starts with **Query** and **Map**, which open that dataset on those pages.
The search box above the table narrows it to the datasets whose name, title or description holds
what you type, and **All**, **Read-write**, **Read-only** and **Aliases** keep one kind. A click
on a column's header sorts by it, and a second click reverses the order; the search and the
sort stay in the page's link. **Columns** shows and hides the other columns: graphs, the memory
mapped, queries, updates, failed requests, the spatial index, the store, when it was attached and
where it lives. Name and the Query and Map buttons always show. Your choice is kept in this browser.
Whatever columns you pick, the table keeps to the page's width on a computer screen; long titles and
descriptions take two lines, and the whole text shows on hover. On a phone the table scrolls
sideways in its own box.

A click on a row opens the dataset's dialog. Its top shows the name, the mode, the title and
the description. Below that, **Open in** opens the dataset in Query, Map, Search, Records,
Explore, API, GraphQL or Shapes, and **Copy SPARQL endpoint** copies its address. A menu on the
left switches between the sections, one at a time:

- **Overview**: the counts (triples, graphs, size on disk, queries, updates, failed requests),
  where it is stored, and whether its spatial index is ready.
- **Connect**: every endpoint of the dataset (SPARQL query and update, the Graph Store, OGC API
  Features, vector tiles, GraphQL, the REST API, VoID), each with the clients that use it and a
  button that copies it.
- **Add data**: drop files to load or lift (see [Add data while the server
  runs](03-data.md#add-data-while-the-server-runs)).
- **Write checks**: whether a write that breaks the dataset's shapes is written or refused (see
  [Refuse writes that break the shapes](06-validation-and-reasoning.md#refuse-writes-that-break-the-shapes)).
- **Limits**: the dataset's limits, when the server has a limits file.
- **Maintenance**: back up, snapshot or detach.

An alias has **Overview**, **Connect**, **Swap target** and **Remove alias** instead. The section
shown is in the page's link (`/$/ui/datasets/ds?section=connect`), so a link can open the
dialog where you need it.

**New dataset**, above the table, first asks what you want to do: **Start empty**, **Restore a
backup**, **Open a directory** that TripleTrail wrote earlier on the server, or **Add an alias**,
another name for a dataset. Pick one and the dialog asks only what that needs, such as a name and
whether to keep the data on disk or in memory, and a sentence under the fields says what will
happen before you press the button. What this server cannot do is greyed out with the reason:
keeping data on disk needs a server started with `--location`, and restoring needs a backup,
which **Tasks & backups** makes.

For Start empty, Restore and Open a directory, **More options** asks which **classes are shown
on the map, in Search and in the APIs**. **Every class in the data**, the default, has
TripleTrail describe each class it finds, so everything works at once. **Only classes with
shapes** shows nothing until you add shapes or a pack, which suits a curated model whose APIs
should stay as they are. A restore and an opened directory start on **As it was**, the choice
the backup or the directory was made with. The Shapes page switches it later
([chapter 10](10-maps-and-apis.md#the-shapes-page)).

Wherever a page shows an IRI, such as `https://example.org/rail#BXC` beside the station you
clicked, the small button after it copies the IRI. **Share** in the top bar copies a link to
what you see: a colleague who opens it gets the same page, with the same query, map position,
filters, open feature or shape. They still need their own access to the dataset. When the link
names a dataset that has been renamed or removed, the page says so and asks for one of the others.

## Ask a question

SPARQL queries describe the triples they look for, with `?variables` where the answer goes.
Paste this in the **Query** page and run it (Ctrl+Enter) to list the stations by name:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?code ?name WHERE {
  ?station a ex:Station ; ex:code ?code ; rdfs:label ?name .
}
ORDER BY ?name
```

<!-- test: output -->
```text
code,name
ANT,Antwerp-Central
BXC,Brussels-Central
BXN,Brussels-North
BXS,Brussels-South
GNT,Ghent-Sint-Pieters
LV,Leuven
LG,Liège-Guillemins
MEC,Mechelen
NAM,Namur
OTN,Ottignies
```

Patterns join on shared variables. This one follows each section to the names of the stations
at its ends, and keeps the sections faster than 150 km/h:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?from ?to ?speed WHERE {
  ?section a ex:Section ; ex:from ?a ; ex:to ?b ; ex:maxSpeed ?speed .
  ?a rdfs:label ?from .
  ?b rdfs:label ?to .
  FILTER(?speed > 150)
}
ORDER BY DESC(?speed) ?from
```

<!-- test: output -->
```text
from,to,speed
Leuven,Liège-Guillemins,300
Brussels-North,Mechelen,160
Brussels-North,Leuven,160
Brussels-South,Ghent-Sint-Pieters,160
Brussels-South,Ottignies,160
Mechelen,Antwerp-Central,160
Ottignies,Namur,160
```

Aggregates count and sum over groups. The length of the network per line:

<!-- test: query -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT ?line (COUNT(?section) AS ?sections) (SUM(?km) AS ?km) WHERE {
  ?section a ex:Section ; ex:line ?line ; ex:lengthKm ?km .
}
GROUP BY ?line
ORDER BY DESC(?km) ?line
```

<!-- test: output -->
```text
line,sections,km
2,1,64
161,2,63
125,1,60
59,1,60
50A,1,55
25,2,43
36,1,30
53,1,24
0,2,4
```

Two patterns that share no variable can still be joined, by a filter that compares their
values. Sections of the same length on different lines:

<!-- test: query -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT ?line ?other ?km WHERE {
  ?a a ex:Section ; ex:line ?line ; ex:lengthKm ?km .
  ?b a ex:Section ; ex:line ?other ; ex:lengthKm ?length .
  FILTER(?km = ?length && ?line < ?other)
}
ORDER BY ?km
```

<!-- test: output -->
```text
line,other,km
161,36,30
125,59,60
```

`=` compares values, not how they are written: `60`, `60.0` and `"6.0E1"^^xsd:double` are
equal, and so is one instant written in two time zones. TripleTrail joins the two patterns
on that value rather than testing every pair of sections, so such a query stays as fast as a
shared variable on a large network.

## See how a query ran

After a query has run, the **Explain** tab of the results shows the plan TripleTrail ran. Its
**Engine** list reads **Detect (TripleTrail)**, and the **Execution plan** gives every step
(joins, sorts, triple patterns) with the rows it gave and the time it took, the slowest step
in orange. **Algebra** below it is the query as SPARQL algebra.

The plan comes from `/ds/explain`, which takes a query like `/ds/query` does:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/explain \
  --data-urlencode 'query=PREFIX ex: <https://example.org/rail#>
SELECT ?code WHERE { ?station a ex:Station ; ex:code ?code } ORDER BY ?code'
```

<!-- test: output contains -->
```text
{"rows":10,
"name":"Sort(ASC(?code))","number of results":10
```

Each step has its `name`, `number of results`, `duration in seconds` and the steps under it
in `children`.

## Why a query has no results

A query that answers nothing usually has one small mistake: a predicate spelt in another case,
`"160"` where the data has the number `160`, `"Leuven"@en` where it has `"Leuven"`, subject and
object swapped. `/ds/why-empty` takes the query as `/ds/query` does and says what it finds,
trying each pattern again on its own:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/why-empty \
  --data-urlencode 'query=PREFIX ex: <https://example.org/rail#>
SELECT ?section WHERE { ?section ex:maxspeed ?speed }'
```

<!-- test: output contains -->
```text
"kind":"predicate-unknown"
"message":"<https://example.org/rail#maxspeed> is not in the data: did you mean <https://example.org/rail#maxSpeed>?"
```

Each hint has its `kind`, the `pattern` it is about, a `message`, a `suggestion` when there is
one, and `examples` from the data. Nothing of this runs unless you ask: a query pays nothing
for it. The hints only read what you may read, so they never tell about data
[access control](12-access-control.md) hides from you.

## The same from the command line

Every dataset answers at the same URLs as Apache Jena Fuseki, so any SPARQL client works with
it. `/ds/query` takes a query; the `Accept` header picks the format of the answer (JSON by
default, CSV here):

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/query -H 'Accept: text/csv' \
  --data-urlencode 'query=SELECT (COUNT(*) AS ?triples) WHERE { ?s ?p ?o }'
```

<!-- test: output -->
```text
triples
158
```

A longer query is easier to keep in a file. Save the query that lists the stations as
`stations.rq`:

<!-- test: file stations.rq -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?code ?name WHERE {
  ?station a ex:Station ; ex:code ?code ; rdfs:label ?name .
}
ORDER BY ?name
LIMIT 3
```

and send it with `@`:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/query -H 'Accept: text/csv' --data-urlencode query@stations.rq
```

<!-- test: output -->
```text
code,name
ANT,Antwerp-Central
BXC,Brussels-Central
BXN,Brussels-North
```

`Accept: application/sparql-results+json` (the default) gives JSON for programs, and
`text/tab-separated-values` TSV.

A program that puts a user's input into a query should not paste it into the text: a quote or
a `}` in it would change the query. Give the value as a parameter instead. `$code` binds the
variable `?code` to one term, written as in N-Triples (`"BXC"` for a string, `<…>` for an IRI),
wherever the query reads it:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/query -H 'Accept: text/csv' \
  --data-urlencode 'query=PREFIX ex: <https://example.org/rail#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?name WHERE { ?station ex:code ?code ; rdfs:label ?name }' \
  --data-urlencode '$code="BXC"'
```

<!-- test: output -->
```text
name
Brussels-Central
```

A value that is not one IRI or literal, or a variable the query does not have, is answered
with 400 and names the parameter. Updates take the same parameters.

A query with a mistake is answered with status 400 and a message that says what is wrong and
where (line and column). Here the prefix `ex:` is used without its `PREFIX` line:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/query --data-urlencode 'query=SELECT ?s WHERE { ?s a ex:Station }'
```

<!-- test: output -->
```text
error at 1:24: unknown prefix ex: in ex:Station; declare it with PREFIX ex: <…>
```

The same messages name a triple pattern without its object, an unknown keyword (`SELEC`), and
a string, IRI or `{` that is not closed. A common slip with `GROUP BY` is to select an expression
that the group does not know. Give it a name in the `GROUP BY`, `(STR(?t) AS ?type)`, and select
that name:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/query \
  --data-urlencode 'query=SELECT (STR(?t) AS ?type) (COUNT(*) AS ?n) WHERE { ?s a ?t } GROUP BY (STR(?t))'
```

<!-- test: output -->
```text
error at 1:13: ?t is used in SELECT but is neither a GROUP BY key nor inside an aggregate: group by it, or name the expression in GROUP BY with AS
```

## What you learnt

- `tripletrail serve --load FILE` starts a server with a file in an in-memory dataset `ds`.
- The web UI at <http://localhost:7878/> queries, maps and describes the data.
- `/ds/query` answers SPARQL from any client, in the format the `Accept` header asks for.
- `$name` parameters give values to a query's variables without writing them into its text.
- A query with a mistake is answered with 400 and says what is wrong, with its line and column.

The data is gone when the server stops. Next, [load, change and keep data](03-data.md).
