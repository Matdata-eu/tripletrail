# 5. Routing over a network

TripleTrail finds routes in your data: shortest and fastest paths, what can be reached within a
distance, routes that only use the tracks a train may use, and more. The functions are
[pgRouting](https://pgrouting.org)'s, with the same names, parameters and result columns. They
work on any data model, because you tell them what the network is with a query.

Start the server with the sample network:

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl
```

## The edge query

A routing function needs the network's edges, each with an id, the vertices at its two ends and
a cost. In pgRouting that is an SQL query; here it is a sub-select that projects `?id`,
`?source`, `?target` and `?cost`. For the sample network, each section is an edge between its
two stations, and its cost is its length:

```sparql
{ SELECT ?id ?source ?target ?cost WHERE {
    ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost .
} }
```

Data in another model only needs another edge query; the routing itself stays the same.

A row whose `?cost` is unbound is left out. A `?cost` that is bound but is not a number is an
error that names the edge, so a cost taken from the wrong property does not look like "no
route". Here the cost is whether a section is electrified, `true` or `false`:

<!-- test: run fails -->
```sh
tripletrail query --data network.ttl --format csv \
  --query 'PREFIX ex: <https://example.org/rail#>
           PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
           PREFIX tt: <http://w3id.org/tripletrail/fn#>
           SELECT ?seq ?km WHERE { SERVICE <http://w3id.org/tripletrail/pgr> {
             [] tt:function pgr:pgr_dijkstra ; pgr:start_vid ex:OTN ; pgr:end_vid ex:LG ;
                pgr:directed false ; pgr:seq ?seq ; pgr:agg_cost ?km .
             { SELECT ?id ?source ?target ?cost WHERE {
                 ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:electrified ?cost } } } }'
```

<!-- test: output contains -->
```text
is not a number
```

The full message names the edge and its value, such as `pgr: ?cost of edge
<https://example.org/rail#S01> is not a number ("true"^^<http://www.w3.org/2001/XMLSchema#boolean>)`.
Over HTTP the query answers 400 with that message.

A misspelt parameter is named as unknown, with the parameter you probably meant:

<!-- test: run fails -->
```sh
tripletrail query --data network.ttl --format csv \
  --query 'PREFIX ex: <https://example.org/rail#>
           PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
           PREFIX tt: <http://w3id.org/tripletrail/fn#>
           SELECT ?seq WHERE { SERVICE <http://w3id.org/tripletrail/pgr> {
             [] tt:function pgr:pgr_dijkstra ; pgr:start_vd ex:OTN ; pgr:end_vid ex:LG ;
                pgr:seq ?seq .
             { SELECT ?id ?source ?target ?cost WHERE {
                 ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost } } } }'
```

<!-- test: output contains -->
```text
unknown parameter pgr:start_vd; did you mean pgr:start_vid?
```

A misspelt function is named the same way, with the function you probably meant:

<!-- test: run fails -->
```sh
tripletrail query --data network.ttl --format csv \
  --query 'PREFIX ex: <https://example.org/rail#>
           PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
           PREFIX tt: <http://w3id.org/tripletrail/fn#>
           SELECT ?seq WHERE { SERVICE <http://w3id.org/tripletrail/pgr> {
             [] tt:function pgr:pgr_dijkstr ; pgr:start_vid ex:OTN ; pgr:end_vid ex:LG ;
                pgr:seq ?seq .
             { SELECT ?id ?source ?target ?cost WHERE {
                 ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost } } } }'
```

<!-- test: output contains -->
```text
unknown function pgr:pgr_dijkstr; did you mean pgr:pgr_dijkstra?
```

A pgRouting function that TripleTrail does not run, such as `pgr:pgr_cuthillMckeeOrdering`, is
named as one: `pgr:pgr_cuthillMckeeOrdering is a pgRouting function TripleTrail does not have`.

## The shortest route

The functions run inside `SERVICE <http://w3id.org/tripletrail/pgr>`. A blank node `[]` holds the
call: `tt:function` names the function, triples with a value are its parameters, and triples
with a variable are the result columns you want. Names in `pgr:` are pgRouting's, names in `tt:`
are TripleTrail's own. The shortest route from Ottignies to
Liège-Guillemins:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?seq ?station ?km WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstra ;
       pgr:start_vid ex:OTN ; pgr:end_vid ex:LG ; pgr:directed false ;
       pgr:seq ?seq ; pgr:node ?node ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost .
    } }
  }
  ?node rdfs:label ?station .
}
ORDER BY ?seq
```

<!-- test: output -->
```text
seq,station,km
1,Ottignies,0
2,Namur,33
3,Liège-Guillemins,93
```

`pgr:directed false` lets trains run both ways along every section. `?agg_cost` is the cost so
far, and the result rows join the rest of the query like any others: here they pick up the
stations' names.

A route without rows doesn't always mean that there is no way: a misspelt station gives none
either. `/ds/why-empty`, or **Why empty** on the Query page, says which it is. Here the end is
`ex:LGG`, which no section has:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/why-empty --data-urlencode 'query=
  PREFIX ex:  <https://example.org/rail#>
  PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
  PREFIX tt:  <http://w3id.org/tripletrail/fn#>
  SELECT ?seq WHERE { SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstra ;
       pgr:start_vid ex:OTN ; pgr:end_vid ex:LGG ; pgr:directed false ; pgr:seq ?seq .
    { SELECT ?id ?source ?target ?cost WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost } } } }'
```

<!-- test: output contains -->
```text
"kind":"end-not-in-network"
"message":"The end <https://example.org/rail#LGG> is not in the network: it is not the ?source or ?target of any edge.
```

## The fastest route

Change the cost and you change what "best" means. With the cost in minutes at each section's
maximum speed, the fastest route goes the long way, over the high-speed line from Leuven:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?seq ?station ?minutes WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstra ;
       pgr:start_vid ex:OTN ; pgr:end_vid ex:LG ; pgr:directed false ;
       pgr:seq ?seq ; pgr:node ?node ; pgr:agg_cost ?time .
    { SELECT ?id ?source ?target ?cost WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ;
            ex:lengthKm ?km ; ex:maxSpeed ?speed .
        BIND(60 * ?km / ?speed AS ?cost)
    } }
  }
  ?node rdfs:label ?station .
  BIND(ROUND(?time) AS ?minutes)
}
ORDER BY ?seq
```

<!-- test: output -->
```text
seq,station,minutes
1,Ottignies,0
2,Brussels-South,11
3,Brussels-Central,14
4,Brussels-North,16
5,Leuven,27
6,Liège-Guillemins,40
```

## Routes to choose from

`tt:alternativeRoutes` returns up to `pgr:K` routes that differ from each other, cheapest
first, numbered by `pgr:path_id`. From Brussels-South to Liège:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX tt:   <http://w3id.org/tripletrail/fn#>
SELECT ?route ?station ?km WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:alternativeRoutes ; pgr:K 3 ;
       pgr:start_vid ex:BXS ; pgr:end_vid ex:LG ; pgr:directed false ;
       pgr:path_id ?route ; pgr:path_seq ?step ; pgr:node ?node ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost .
    } }
  }
  ?node rdfs:label ?station .
}
ORDER BY ?route ?step
```

<!-- test: output -->
```text
route,station,km
1,Brussels-South,0
1,Brussels-Central,2
1,Brussels-North,4
1,Leuven,34
1,Liège-Guillemins,98
2,Brussels-South,0
2,Ottignies,30
2,Namur,63
2,Liège-Guillemins,123
```

Two routes come back, not three. The one over Mechelen, 112 km, runs with the first for 68 km:
61% of it, and at most 60% may be shared. `tt:max_shared 0.7` lets it in. No route is more
than 1.5 times as long as the best one, unless `tt:max_stretch` says otherwise. On a network of
tracks, `tt:group_by "c_line"` makes all tracks of one line count as the same, so that the
second track of a line is not another route; see
[alternative routes](../routing.md#alternative-routes).

## Only where the train may go

An electric train cannot use the section from Ghent to Antwerp, which has no overhead line.
Extra columns of the edge query named `?c_…` can be tested with `tt:constraint`, a SPARQL
expression; edges that fail it are left out. Write several conditions in one expression, joined
with `&&`: a second `tt:constraint` is refused. `tt:route` is `pgr_dijkstra` with constraints:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?seq ?station ?km WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:route ;
       pgr:start_vid ex:GNT ; pgr:end_vid ex:ANT ; pgr:directed false ;
       tt:constraint "?c_electrified" ;
       pgr:seq ?seq ; pgr:node ?node ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost ?c_electrified WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ;
            ex:lengthKm ?cost ; ex:electrified ?c_electrified .
    } }
  }
  ?node rdfs:label ?station .
}
ORDER BY ?seq
```

<!-- test: output -->
```text
seq,station,km
1,Ghent-Sint-Pieters,0
2,Brussels-South,55
3,Brussels-Central,57
4,Brussels-North,59
5,Mechelen,79
6,Antwerp-Central,102
```

Without the constraint the route is the direct section, 60 km. To see why a route is not
taken, `tt:compatibilityReport` with a start and an end routes without the constraint and
checks each section of that route: one row per step, with `tt:conforms`, and a row with a
`tt:message` for each reason a section fails.

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?seq ?line ?conforms ?message WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:compatibilityReport ;
       pgr:start_vid ex:GNT ; pgr:end_vid ex:ANT ; pgr:directed false ;
       tt:constraint "?c_electrified" ;
       pgr:seq ?seq ; pgr:edge ?section ; tt:conforms ?conforms ; tt:message ?message .
    { SELECT ?id ?source ?target ?cost ?c_electrified WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ;
            ex:lengthKm ?cost ; ex:electrified ?c_electrified .
    } }
  }
  ?section ex:line ?line .
}
ORDER BY ?seq ?message
```

<!-- test: output -->
```text
seq,line,conforms,message
1,59,false,
1,59,false,tt:constraint ?c_electrified is false
```

The functions over the whole network take a constraint too. `pgr_connectedComponents` gives the
parts that electric trains can get around in, each named after one of its stations:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?part ?stations WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_connectedComponents ;
       tt:constraint "?c_electrified" ;
       pgr:component ?part ; pgr:size ?stations .
    { SELECT ?id ?source ?target ?cost ?c_electrified WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ;
            ex:lengthKm ?cost ; ex:electrified ?c_electrified .
    } }
  }
}
```

<!-- test: output -->
```text
part,stations
https://example.org/rail#ANT,10
```

One part with 10 stations: an electric train that is on this network can reach all of it.

Constraints can combine several columns, such as `"?c_gauge = 1435 && ?c_axleLoad >= 22.5"`.
When a number is stored as text, cast it: `"xsd:decimal(?c_axleLoad) >= 22.5"`. Rules about which
vehicle may use which track can also be written in SHACL and read from the data, next.

## Which vehicles may go

On data in the vocabulary of the EU's register of railway infrastructure (RINF), a vehicle type
says what it needs, a running track says what it offers, and a rule compares the two:
`tt:vehicle` names the vehicle, `tt:rules` the named graph of rules, and an edge whose track
breaks a rule is left out. Here is a small made-up network in that vocabulary, in a dataset of
its own. The direct section from Harbour to Market is broad gauge (1668 mm); the way through
Junction is standard gauge (1435 mm), as is the vehicle:

<!-- test: file era-network.ttl -->
```turtle
@prefix era:   <http://data.europa.eu/949/> .
@prefix gauge: <http://data.europa.eu/949/concepts/nominal-track-gauges/> .
@prefix ex:    <https://example.org/rail#> .

ex:HarbourMarket a era:SectionOfLine ; era:opStart ex:Harbour ; era:opEnd ex:Market ;
  era:lengthOfSectionOfLine 15 .
ex:HarbourJunction a era:SectionOfLine ; era:opStart ex:Harbour ; era:opEnd ex:Junction ;
  era:lengthOfSectionOfLine 12 .
ex:JunctionMarket a era:SectionOfLine ; era:opStart ex:Junction ; era:opEnd ex:Market ;
  era:lengthOfSectionOfLine 10 .
ex:MarketMill a era:SectionOfLine ; era:opStart ex:Market ; era:opEnd ex:Mill ;
  era:lengthOfSectionOfLine 5 .

ex:HarbourMarket-1 a era:RunningTrack ; era:isPartOf ex:HarbourMarket ; era:wheelSetGauge gauge:1668 .
ex:HarbourJunction-1 a era:RunningTrack ; era:isPartOf ex:HarbourJunction ; era:wheelSetGauge gauge:1435 .
ex:JunctionMarket-1 a era:RunningTrack ; era:isPartOf ex:JunctionMarket ; era:wheelSetGauge gauge:1435 .
ex:MarketMill-1 a era:RunningTrack ; era:isPartOf ex:MarketMill ; era:wheelSetGauge gauge:1435 .

ex:standardGauge a era:VehicleType ; era:wheelSetGauge gauge:1435 .
```

The rule, as the RINF profile shipped in
[`profiles/rinf-compatibility.ttl`](../../profiles/rinf-compatibility.ttl) writes it (the
profile also has rules for the energy supply, ETCS level, train protection, axle load and
more; load the whole file the same way to use them all):

<!-- test: file gauge-rule.ttl -->
```turtle
@prefix compat: <http://w3id.org/tripletrail/compat#> .
@prefix era:    <http://data.europa.eu/949/> .
@prefix rdfs:   <http://www.w3.org/2000/01/rdf-schema#> .
@prefix rinf:   <http://w3id.org/tripletrail/compat/rinf#> .
@prefix sh:     <http://www.w3.org/ns/shacl#> .

rinf:wheelSetGauge a compat:Rule ;
    rdfs:label "Nominal track gauge" ;
    compat:vehiclePath era:wheelSetGauge ;
    compat:edgePath era:wheelSetGauge ;
    compat:constraint sh:hasValue .
```

<!-- test: run -->
```sh
curl -s -o /dev/null -X POST 'http://localhost:7878/$/datasets?name=era&type=mem'
curl -s -X POST http://localhost:7878/era/data -H 'Content-Type: text/turtle' \
  --data-binary @era-network.ttl
curl -s -X PUT 'http://localhost:7878/era/data?graph=https://example.org/rail%23rinf' \
  -H 'Content-Type: text/turtle' --data-binary @gauge-rule.ttl
```

Each section is an edge, and `tt:focus "c_track"` checks its running track rather than the
section itself. Without it the rules find no gauge anywhere and every train may go everywhere, so
the Query page then shows a warning. `tt:route` with the vehicle goes round by Junction:

<!-- test: query era -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX era:  <http://data.europa.eu/949/>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?seq ?section ?km WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:route ;
       pgr:start_vid ex:Harbour ; pgr:end_vid ex:Mill ; pgr:directed false ;
       tt:vehicle ex:standardGauge ; tt:rules ex:rinf ; tt:focus "c_track" ;
       pgr:seq ?seq ; pgr:edge ?edge ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
}
ORDER BY ?seq
```

<!-- test: output -->
```text
seq,section,km
1,HarbourJunction,0
2,JunctionMarket,12
3,MarketMill,22
4,,27
```

The last row is the end of the route, where there is no edge.

A vehicle that is not in the data, such as one a user has just put together, can be given in
the query: rows of `?v_property` and `?v_value` take the place of `tt:vehicle`, and nothing is
stored. This one is broad gauge, so it takes the direct section to Market:

<!-- test: query era -->
```sparql
PREFIX ex:    <https://example.org/rail#>
PREFIX era:   <http://data.europa.eu/949/>
PREFIX gauge: <http://data.europa.eu/949/concepts/nominal-track-gauges/>
PREFIX pgr:   <http://w3id.org/tripletrail/pgr#>
PREFIX tt:    <http://w3id.org/tripletrail/fn#>
SELECT ?seq ?section ?km WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:route ;
       pgr:start_vid ex:Harbour ; pgr:end_vid ex:Market ; pgr:directed false ;
       tt:rules ex:rinf ; tt:focus "c_track" ;
       pgr:seq ?seq ; pgr:edge ?edge ; pgr:agg_cost ?km .
    VALUES (?v_property ?v_value) { (era:wheelSetGauge gauge:1668) }
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
}
ORDER BY ?seq
```

<!-- test: output -->
```text
seq,section,km
1,HarbourMarket,0
2,,15
```

`tt:compatibilityReport` with the vehicle type and the start and end of the first route says
why it went round: it takes the route the vehicle would take if every track allowed it, and
checks it step by step. The failing step has a row for each rule it breaks, with the track's
value and the vehicle's. Of a section with several tracks each one is checked, and the section
fails when one of them does, as it does for `tt:route`:

<!-- test: query era -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX era:  <http://data.europa.eu/949/>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?seq ?section ?conforms ?rule ?track ?vehicle WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:compatibilityReport ;
       pgr:start_vid ex:Harbour ; pgr:end_vid ex:Mill ; pgr:directed false ;
       tt:vehicle ex:standardGauge ; tt:rules ex:rinf ; tt:focus "c_track" ;
       pgr:seq ?seq ; pgr:edge ?edge ; tt:conforms ?conforms ; tt:rule ?r ;
       tt:value ?value ; tt:vehicle_value ?vehicle_value .
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
  BIND(STRAFTER(STR(?r), "#") AS ?rule)
  BIND(STRAFTER(STR(?value), "gauges/") AS ?track)
  BIND(STRAFTER(STR(?vehicle_value), "gauges/") AS ?vehicle)
}
ORDER BY ?seq ?rule
```

<!-- test: output -->
```text
seq,section,conforms,rule,track,vehicle
1,HarbourMarket,false,,,
1,HarbourMarket,false,wheelSetGauge,1668,1435
2,MarketMill,true,,,
```

`tt:message` gives the reason in words, naming the rule by its label, with the vehicle's
value and the track's. Without a start and an end, the report checks every edge of the network
instead, with a row for each reason an edge fails:

<!-- test: query era -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX era:  <http://data.europa.eu/949/>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?section ?message WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:compatibilityReport ;
       tt:vehicle ex:standardGauge ; tt:rules ex:rinf ; tt:focus "c_track" ;
       pgr:edge ?edge ; tt:message ?message .
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
}
```

<!-- test: output -->
```text
section,message
HarbourMarket,"Nominal track gauge: the vehicle needs 1435, the edge has 1668"
```

When a train has no route at all, `tt:routeBlockers` says what is in the way. It takes the same
input as `tt:route` and gives the fewest edges that would have to be allowed for a route to exist,
each with the rule that leaves it out. The broad gauge train from before got to Market, but not to
Mill:

<!-- test: query era -->
```sparql
PREFIX ex:    <https://example.org/rail#>
PREFIX era:   <http://data.europa.eu/949/>
PREFIX gauge: <http://data.europa.eu/949/concepts/nominal-track-gauges/>
PREFIX pgr:   <http://w3id.org/tripletrail/pgr#>
PREFIX tt:    <http://w3id.org/tripletrail/fn#>
SELECT ?reason ?section ?from ?message WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:routeBlockers ;
       pgr:start_vid ex:Harbour ; pgr:end_vid ex:Mill ; pgr:directed false ;
       tt:rules ex:rinf ; tt:focus "c_track" ;
       tt:reason ?reason ; pgr:edge ?edge ; pgr:source ?source ; tt:message ?message .
    VALUES (?v_property ?v_value) { (era:wheelSetGauge gauge:1668) }
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
  BIND(STRAFTER(STR(?source), "#") AS ?from)
}
```

<!-- test: output -->
```text
reason,section,from,message
blocked,MarketMill,Market,"Nominal track gauge: the vehicle needs 1668, the edge has 1435"
```

So Market is where the train has to stop. No rows mean that there is a route, and another
`tt:reason` means that no rule is to blame: the network itself
[does not connect the two](../routing.md#why-there-is-no-route-ttrouteblockers).

The cargo can go on from there in another train. `tt:routeStaged` finds one route over several
vehicles: `?vehicle` names each of them next to its values, and a second table says where to change
and what that costs, here as many kilometres as it is worth. The standard gauge train alone went
through Junction, 27 km. A change at Market is better:

<!-- test: query era -->
```sparql
PREFIX ex:    <https://example.org/rail#>
PREFIX era:   <http://data.europa.eu/949/>
PREFIX gauge: <http://data.europa.eu/949/concepts/nominal-track-gauges/>
PREFIX pgr:   <http://w3id.org/tripletrail/pgr#>
PREFIX tt:    <http://w3id.org/tripletrail/fn#>
SELECT ?seq ?leg ?train ?at ?section ?km WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:routeStaged ;
       pgr:start_vid ex:Harbour ; pgr:end_vid ex:Mill ; pgr:directed false ;
       tt:rules ex:rinf ; tt:focus "c_track" ;
       pgr:seq ?seq ; tt:leg ?leg ; tt:vehicle ?vehicle ;
       pgr:node ?node ; pgr:edge ?edge ; pgr:agg_cost ?km .
    VALUES (?vehicle ?v_property ?v_value) {
      (ex:broadTrain era:wheelSetGauge gauge:1668)
      (ex:standardTrain era:wheelSetGauge gauge:1435)
    }
    VALUES (?h_node ?h_from ?h_to ?h_cost) {
      (ex:Market ex:broadTrain ex:standardTrain 3)
    }
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?vehicle), "#") AS ?train)
  BIND(STRAFTER(STR(?node), "#") AS ?at)
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
}
ORDER BY ?seq
```

<!-- test: output -->
```text
seq,leg,train,at,section,km
1,1,broadTrain,Harbour,HarbourMarket,0
2,1,broadTrain,Market,,15
3,2,standardTrain,Market,MarketMill,18
4,2,standardTrain,Mill,,23
```

The second row is the change of trains. A route changes at most twice, or as often as
`tt:max_handovers` says; the reference has [the rest](../routing.md#one-route-over-several-vehicles-ttroutestaged).

Data has gaps too. Say the line goes on from Mill to a Quarry, and nobody has recorded the gauge
of its track. A track without a value passes, unless the rule says otherwise: with
`compat:whenMissing compat:Fail` it fails, and with `compat:Unknown` the report says that it
cannot tell. Add the section, and that line to the rule:

<!-- test: run -->
```sh
curl -s http://localhost:7878/era/update --data-urlencode 'update=
  PREFIX ex:     <https://example.org/rail#>
  PREFIX era:    <http://data.europa.eu/949/>
  PREFIX compat: <http://w3id.org/tripletrail/compat#>
  INSERT DATA {
    ex:MillQuarry a era:SectionOfLine ; era:opStart ex:Mill ; era:opEnd ex:Quarry ;
      era:lengthOfSectionOfLine 4 .
    ex:MillQuarry-1 a era:RunningTrack ; era:isPartOf ex:MillQuarry .
    GRAPH ex:rinf {
      <http://w3id.org/tripletrail/compat/rinf#wheelSetGauge> compat:whenMissing compat:Unknown
    }
  }'
```

<!-- test: query era -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX era:  <http://data.europa.eu/949/>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?section ?result ?message WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:compatibilityReport ;
       tt:vehicle ex:standardGauge ; tt:rules ex:rinf ; tt:focus "c_track" ;
       pgr:edge ?edge ; tt:result ?result ; tt:message ?message .
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
}
ORDER BY ?section
```

<!-- test: output -->
```text
section,result,message
HarbourMarket,fail,"Nominal track gauge: the vehicle needs 1435, the edge has 1668"
MillQuarry,unknown,"Nominal track gauge: the vehicle needs 1435, the edge has none"
```

A route still takes such a section. Add `tt:unknown "fail"` to the call for only the routes the
data vouches for.

Sometimes other data tells what the missing value is. The section to the Quarry belongs to a railway
that is broad gauge everywhere, so nobody wrote the gauge on its track. `compat:implied` on the rule
says so. `compat:when` is a SHACL shape for the tracks it is about, and `compat:value` the gauge they
count as having:

<!-- test: run -->
```sh
curl -s http://localhost:7878/era/update --data-urlencode 'update=
  PREFIX ex:     <https://example.org/rail#>
  PREFIX sh:     <http://www.w3.org/ns/shacl#>
  PREFIX compat: <http://w3id.org/tripletrail/compat#>
  INSERT DATA {
    ex:MillQuarry-1 ex:railway ex:QuarryRailway .
    GRAPH ex:rinf {
      <http://w3id.org/tripletrail/compat/rinf#wheelSetGauge> compat:implied [
        compat:when [ sh:path ex:railway ; sh:hasValue ex:QuarryRailway ] ;
        compat:value <http://data.europa.eu/949/concepts/nominal-track-gauges/1668> ] .
    }
  }'
```

The same report now knows that the train cannot run there, and why:

<!-- test: query era -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX era:  <http://data.europa.eu/949/>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?section ?result ?message WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:compatibilityReport ;
       tt:vehicle ex:standardGauge ; tt:rules ex:rinf ; tt:focus "c_track" ;
       pgr:edge ?edge ; tt:result ?result ; tt:message ?message .
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
}
ORDER BY ?section
```

<!-- test: output -->
```text
section,result,message
HarbourMarket,fail,"Nominal track gauge: the vehicle needs 1435, the edge has 1668"
MillQuarry,fail,"Nominal track gauge: the vehicle needs 1435, the edge has none, which counts as 1668"
```

A value may also be recorded one level up, on the section instead of its track. For that a rule
has a `compat:fallbackPath`, which is read only where the track itself says nothing:

<!-- test: run -->
```sh
curl -s http://localhost:7878/era/update --data-urlencode 'update=
  PREFIX ex:     <https://example.org/rail#>
  PREFIX era:    <http://data.europa.eu/949/>
  PREFIX compat: <http://w3id.org/tripletrail/compat#>
  INSERT DATA {
    ex:MillQuarry era:wheelSetGauge <http://data.europa.eu/949/concepts/nominal-track-gauges/1435> .
    GRAPH ex:rinf {
      <http://w3id.org/tripletrail/compat/rinf#wheelSetGauge>
        compat:fallbackPath ( era:isPartOf era:wheelSetGauge ) .
    }
  }'
```

Now the section says that it has been rebuilt to standard gauge, which goes before what the railway
implies, so the Quarry is no longer in the report:

<!-- test: query era -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX era:  <http://data.europa.eu/949/>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?section ?result WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:compatibilityReport ;
       tt:vehicle ex:standardGauge ; tt:rules ex:rinf ; tt:focus "c_track" ;
       pgr:edge ?edge ; tt:result ?result .
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
}
```

<!-- test: output -->
```text
section,result
HarbourMarket,fail
```

Without a `compat:value`, a track that `compat:implied` is about passes the rule: that is for data which says that a property
[does not apply](../routing.md#when-other-data-tells-what-a-missing-value-means).

A rule of your own can also say what a vehicle's value stands for. Here a track may be for quiet
trains only, or only at night. A quiet train runs on any track. A loud one runs where nothing is
asked of it, and perhaps where only the night is quiet, which depends on the hour:

<!-- test: run -->
```sh
curl -s http://localhost:7878/era/update --data-urlencode 'update=
  PREFIX ex:     <https://example.org/rail#>
  PREFIX sh:     <http://www.w3.org/ns/shacl#>
  PREFIX compat: <http://w3id.org/tripletrail/compat#>
  INSERT DATA {
    ex:HarbourMarket-1 ex:quiet ex:Always .
    ex:MillQuarry-1 ex:quiet ex:AtNight .
    GRAPH ex:noise {
      ex:quietRule a compat:Rule ; compat:constraint sh:in ;
        compat:vehiclePath ex:noise ; compat:edgePath ex:quiet ;
        compat:option [ compat:choice ex:Quiet ; compat:anyEdge true ] ,
                      [ compat:choice ex:Loud ; compat:maybe ex:AtNight ] .
    }
  }'
```

The train itself can be in the query, as a `VALUES` block of its properties:

<!-- test: query era -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX era:  <http://data.europa.eu/949/>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?section ?result ?value WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:compatibilityReport ;
       tt:rules ex:noise ; tt:focus "c_track" ;
       pgr:edge ?edge ; tt:result ?result ; tt:value ?value .
    VALUES (?v_property ?v_value) { (ex:noise ex:Loud) }
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
}
ORDER BY ?section
```

<!-- test: output -->
```text
section,result,value
HarbourMarket,fail,https://example.org/rail#Always
MillQuarry,unknown,https://example.org/rail#AtNight
```

Both rules can live in one graph, and a call can check only some of them. Put them together, and say
of each what kind of rule it is, in a property of your own:

<!-- test: run -->
```sh
curl -s http://localhost:7878/era/update --data-urlencode 'update=
  PREFIX ex: <https://example.org/rail#>
  INSERT { GRAPH ex:allRules { ?s ?p ?o } }
  WHERE { GRAPH ?g { ?s ?p ?o } FILTER(?g IN (ex:rinf, ex:noise)) } ;
  INSERT DATA { GRAPH ex:allRules {
    <http://w3id.org/tripletrail/compat/rinf#wheelSetGauge> ex:kind ex:Technical .
    ex:quietRule ex:kind ex:Operating .
  } }'
```

A sub-select that projects `?rule` chooses. Here only the operating rules count, for a loud train of
standard gauge:

<!-- test: query era -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX era:  <http://data.europa.eu/949/>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?section ?result ?broken WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:compatibilityReport ;
       tt:rules ex:allRules ; tt:focus "c_track" ;
       pgr:edge ?edge ; tt:result ?result ; tt:rule ?broken .
    VALUES (?v_property ?v_value) {
      (ex:noise ex:Loud)
      (era:wheelSetGauge <http://data.europa.eu/949/concepts/nominal-track-gauges/1435>)
    }
    { SELECT ?rule WHERE { GRAPH ex:allRules { ?rule ex:kind ex:Operating } } }
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
}
ORDER BY ?section
```

<!-- test: output -->
```text
section,result,broken
HarbourMarket,fail,https://example.org/rail#quietRule
MillQuarry,unknown,https://example.org/rail#quietRule
```

Without the sub-select, the gauge of the section from Harbour to Market is in the report as well.

Sometimes no route passes every rule, and the question is which one is the least bad. For a loud
train of broad gauge there is none from Harbour to Market: the direct section wants quiet trains, and
the way through Junction has another gauge. A price in `?fail` keeps an edge that fails the rule, and
makes it dearer: here breaking an operating rule costs half the section's length extra. A technical
rule has no price, so what fails it is still left out:

<!-- test: query era -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX era:  <http://data.europa.eu/949/>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?section ?km ?penalty ?result WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:route ;
       pgr:start_vid ex:Harbour ; pgr:end_vid ex:Market ; pgr:directed false ;
       tt:rules ex:allRules ; tt:focus "c_track" ;
       pgr:edge ?edge ; pgr:cost ?km ; tt:penalty ?penalty ; tt:result ?result .
    VALUES (?v_property ?v_value) {
      (ex:noise ex:Loud)
      (era:wheelSetGauge <http://data.europa.eu/949/concepts/nominal-track-gauges/1668>)
    }
    { SELECT ?rule ?fail WHERE {
        GRAPH ex:allRules { ?rule ex:kind ?kind }
        VALUES (?kind ?fail) { (ex:Technical UNDEF) (ex:Operating 0.5) } } }
    { SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
            era:lengthOfSectionOfLine ?cost .
        ?c_track era:isPartOf ?id .
    } }
  }
  FILTER(BOUND(?edge))
  BIND(STRAFTER(STR(?edge), "#") AS ?section)
}
```

<!-- test: output -->
```text
section,km,penalty,result
HarbourMarket,15,7.5,fail
```

The length stays the section's own, and `tt:penalty` says what the rules added to it.
[Penalties](../routing.md#penalties-instead-of-leaving-edges-out) has the rest, also for what the
data leaves unknown.

A rule with its own `sh:message` gives that instead. See [compatibility](../routing.md#compatibility-shacl) for
how rules are written and what the profile covers.

In RINF data a section often has several tracks, and the queries above leave a section out when
one of its tracks fails. The edge query
[`profiles/era-sol-tracks.rq`](../../profiles/era-sol-tracks.rq) makes an edge of every track
instead, so a route takes the track that fits and names it:
[Network profiles](../routing.md#network-profiles) says which query suits which data.

## A planned network next to the one in use

A planned network can stand in a named graph next to the one in use. `FROM` says which of them
a query reads, and the routing functions follow it. Here the plan replaces the way over Leuven
by one direct section:

<!-- test: file planned.trig -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:P1 a ex:Section ; ex:from ex:BXN ; ex:to ex:LV ; ex:lengthKm 28 .
ex:P2 a ex:Section ; ex:from ex:LV ; ex:to ex:LG ; ex:lengthKm 70 .
GRAPH ex:plan2040 { ex:P9 a ex:Section ; ex:from ex:BXN ; ex:to ex:LG ; ex:lengthKm 90 . }
```

<!-- test: run -->
```sh
tripletrail query --data planned.trig --format csv \
  --query 'PREFIX ex: <https://example.org/rail#>
           PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
           PREFIX tt: <http://w3id.org/tripletrail/fn#>
           SELECT ?edge ?km FROM ex:plan2040 WHERE {
             SERVICE <http://w3id.org/tripletrail/pgr> {
               [] tt:function pgr:pgr_dijkstra ; pgr:start_vid ex:BXN ; pgr:end_vid ex:LG ;
                  pgr:edge ?edge ; pgr:cost ?km .
               { SELECT ?id ?source ?target ?cost WHERE {
                   ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost } } }
             FILTER(BOUND(?edge)) }'
```

<!-- test: output contains -->
```text
edge,km
https://example.org/rail#P9,90
```

Without `FROM` the route takes `P1` and `P2`, the sections of the default graph. In an update,
`USING` and `WITH` say the same.

## A journey by timetable

A traveller can't leave when they like: a train runs at its time. `tt:routeAt` finds the
earliest arrival over edges that exist only at their departures. Here are the last trains of an
evening, in a graph of their own, and the walk between two stations:

<!-- test: update -->
```sparql
PREFIX ex:  <https://example.org/rail#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
INSERT DATA { GRAPH ex:timetable {
  ex:IC2330 ex:from ex:OTN ; ex:to ex:BXC ; ex:minutes 22 ; ex:leaves "2026-06-01T23:30:00Z"^^xsd:dateTime .
  ex:L2335  ex:from ex:OTN ; ex:to ex:LV ; ex:minutes 95 ; ex:leaves "2026-06-01T23:35:00Z"^^xsd:dateTime .
  ex:IC0010 ex:from ex:BXN ; ex:to ex:LV ; ex:minutes 18 ; ex:leaves "2026-06-02T00:10:00Z"^^xsd:dateTime .
  ex:IC0025 ex:from ex:BXN ; ex:to ex:LV ; ex:minutes 18 ; ex:leaves "2026-06-02T00:25:00Z"^^xsd:dateTime .
  ex:walk   ex:from ex:BXC ; ex:to ex:BXN ; ex:minutes 25 .
} }
```

A train gets the cost `-1`, "no edge", and a period that opens it for the second in which it
leaves, with the time of the ride as its cost. The walk is an ordinary edge. Times are in seconds:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX tt:   <http://w3id.org/tripletrail/fn#>
PREFIX xsd:  <http://www.w3.org/2001/XMLSchema#>
SELECT ?station ?time ?take WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:routeAt ;
       pgr:start_vid ex:OTN ; pgr:end_vid ex:LV ;
       tt:departure "2026-06-01T23:20:00Z"^^xsd:dateTime ;
       pgr:seq ?seq ; pgr:node ?node ; tt:time ?time ; pgr:edge ?take .
    { SELECT ?id ?source ?target ?cost WHERE {
        GRAPH ex:timetable {
          ?id ex:from ?source ; ex:to ?target ; ex:minutes ?minutes .
          OPTIONAL { ?id ex:leaves ?leaves }
        }
        BIND(IF(BOUND(?leaves), -1, ?minutes * 60) AS ?cost)
    } }
    { SELECT ?edge ?t_from ?t_to ?t_cost WHERE {
        GRAPH ex:timetable { ?edge ex:leaves ?t_from ; ex:minutes ?minutes }
        BIND(?t_from + "PT1S"^^xsd:dayTimeDuration AS ?t_to)
        BIND(?minutes * 60 AS ?t_cost)
    } }
  }
  ?node rdfs:label ?station .
}
ORDER BY ?seq
```

<!-- test: output -->
```text
station,time,take
Ottignies,2026-06-01T23:20:00Z,https://example.org/rail#IC2330
Brussels-Central,2026-06-01T23:52:00Z,https://example.org/rail#walk
Brussels-North,2026-06-02T00:17:00Z,https://example.org/rail#IC0025
Leuven,2026-06-02T00:43:00Z,
```

The traveller misses the train of 00:10, as the walk ends at 00:17, and takes the next. The slow
direct train would arrive at 01:10. The rules for periods are in
[time-dependent routing](../routing.md#time-dependent-routing).

## How far can you get

`pgr_drivingDistance` gives every station reachable within a cost, here 30 km of
Brussels-North:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station ?km WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_drivingDistance ;
       pgr:start_vid ex:BXN ; pgr:distance 30 ; pgr:directed false ;
       pgr:node ?node ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost .
    } }
  }
  ?node rdfs:label ?station .
}
ORDER BY ?km ?station
```

<!-- test: output -->
```text
station,km
Brussels-North,0
Brussels-Central,2
Brussels-South,4
Mechelen,20
Leuven,30
```

With several starts, each of them gives its own rows. Add `pgr:equicost true` to give every station
to its nearest start only, for example to divide the network between two depots. `pgr:depth` is the
number of sections on the way:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?depot ?station ?sections ?km WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_drivingDistance ;
       pgr:start_vid ex:ANT, ex:NAM ; pgr:distance 200 ; pgr:directed false ;
       pgr:equicost true ;
       pgr:start_vid ?start ; pgr:node ?node ; pgr:depth ?sections ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost .
    } }
  }
  ?start rdfs:label ?depot .
  ?node rdfs:label ?station .
}
ORDER BY ?depot ?km ?station
```

<!-- test: output -->
```text
depot,station,sections,km
Antwerp-Central,Antwerp-Central,0,0
Antwerp-Central,Mechelen,1,23
Antwerp-Central,Brussels-North,2,43
Antwerp-Central,Brussels-Central,3,45
Antwerp-Central,Brussels-South,4,47
Antwerp-Central,Leuven,2,47
Antwerp-Central,Ghent-Sint-Pieters,1,60
Namur,Namur,0,0
Namur,Ottignies,1,33
Namur,Liège-Guillemins,1,60
```

## Distances between several stations

`pgr_dijkstraCostMatrix` gives the cost between every pair of a set of vertices, such as the
matrix a tour planner needs. As in pgRouting, it takes one set: here three stations given as
`pgr:start_vid`, with no `pgr:end_vid`:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?from ?to ?km WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstraCostMatrix ;
       pgr:start_vid ex:OTN, ex:NAM, ex:LG ; pgr:directed false ;
       pgr:start_vid ?s ; pgr:end_vid ?e ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost .
    } }
  }
  ?s ex:code ?from . ?e ex:code ?to .
}
ORDER BY ?from ?to
```

<!-- test: output -->
```text
from,to,km
LG,NAM,60
LG,OTN,93
NAM,LG,60
NAM,OTN,33
OTN,LG,93
OTN,NAM,33
```

Each ordered pair of different stations has a row. To ask for the costs from some vertices to
others, give the others as `pgr:end_vid`. The other `*CostMatrix` functions
(`pgr_aStarCostMatrix`, `pgr_bdDijkstraCostMatrix`, `pgr_withPointsCostMatrix`, ...) work the
same way.

To know only which of them is nearest, use `pgr_dijkstraNearCost`. It gives the shortest of all
the routes asked for, and with `pgr:global false` the shortest from each start. Say trains are
serviced in Ghent and Liège: where does each of three stations send its train?

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?from ?depot ?km WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstraNearCost ; pgr:global false ;
       pgr:start_vid ex:NAM, ex:BXN, ex:ANT ; pgr:end_vid ex:GNT, ex:LG ; pgr:directed false ;
       pgr:start_vid ?s ; pgr:end_vid ?e ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost .
    } }
  }
  ?s ex:code ?from .
  ?e ex:code ?depot .
}
ORDER BY ?from
```

<!-- test: output -->
```text
from,depot,km
ANT,GNT,60
BXN,GNT,59
NAM,LG,60
```

`pgr:cap 2` gives the two nearest of each.

## From every station a query finds

The vertices can also come from the data: give `pgr:start_vid` (or `pgr:end_vid`) a variable
that the pattern before the `SERVICE` binds. The search runs once for all its values, and each
answer row binds the variable to its own start, so the answers join back to the rows they came
from. Here, the distance to Liège from every station whose code is OTN or NAM:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?from ?km WHERE {
  ?s ex:code ?from . FILTER(?from IN ("OTN", "NAM"))
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstraCost ;
       pgr:start_vid ?s ; pgr:end_vid ex:LG ; pgr:directed false ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost .
    } }
  }
}
ORDER BY ?from
```

<!-- test: output -->
```text
from,km
NAM,60
OTN,93
```

The values may also come from a `VALUES` block or a sub-select inside the `SERVICE`. With a
variable in both `pgr:start_vid` and `pgr:end_vid`, a row of values is a pair: `VALUES (?s ?e)
{ (ex:OTN ex:LG) (ex:NAM ex:OTN) }` asks for those two routes, not for all four combinations.
`path:source` and `path:target` of the [hops search](#hops-over-any-links) take a variable the
same way. In a SHACL rule, `pgr:start_vid $this` routes from each focus node: see
[routing in SHACL rules](../routing.md#vertices-from-the-data).

## The route on a map

When the edge query also projects `?geom`, a section's line, the route can be returned as
one geometry. `tt:routeGeometry` is the whole route as a line and `tt:routeAsList` its
sections in order; asking only for route-level columns gives one row per route:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?km ?sections ?geometry WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstra ;
       pgr:start_vid ex:OTN ; pgr:end_vid ex:LG ; pgr:directed false ;
       pgr:agg_cost ?km ; tt:routeAsList ?sections ; tt:routeGeometry ?geometry .
    { SELECT ?id ?source ?target ?cost ?geom WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost ;
            geo:hasGeometry/geo:asWKT ?geom .
    } }
  }
}
```

<!-- test: output -->
```text
km,sections,geometry
93,https://example.org/rail#S10 https://example.org/rail#S11,"LINESTRING(4.5694 50.6735,4.8622 50.4687,5.5667 50.6245)"
```

Run it on the **Query** page and open the **Geo** tab of the results to see it.

## Hops over any links

Routing weighs every edge by its cost. Some questions only count steps: which stations are at
most two sections from Brussels-North? A property path with bounds, `{1,2}`, follows one or
two steps. Here a step goes from a station, through a section that starts or ends there, to
the station at the other end:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station WHERE {
  ex:BXN (^ex:from/ex:to | ^ex:to/ex:from){1,2} ?near .
  FILTER(?near != ex:BXN)
  ?near rdfs:label ?station .
}
ORDER BY ?station
```

<!-- test: output -->
```text
station
Antwerp-Central
Brussels-Central
Brussels-South
Leuven
Liège-Guillemins
Mechelen
```

`SERVICE <http://w3id.org/tripletrail/path>` gives the paths themselves. Without a target, every
station reached is an end, with the fewest sections it takes to get there:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX path: <http://w3id.org/tripletrail/path#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station ?hops WHERE {
  SERVICE <http://w3id.org/tripletrail/path> {
    [] path:source ex:BXN ; path:direction "both" ; path:minLength 1 ;
       path:end ?end ; path:length ?hops .
    { SELECT ?a ?b WHERE { ?s ex:from ?a ; ex:to ?b } }
  }
  ?end rdfs:label ?station .
}
ORDER BY ?hops ?station
```

<!-- test: output -->
```text
station,hops
Brussels-Central,1
Leuven,1
Mechelen,1
Antwerp-Central,2
Brussels-South,2
Liège-Guillemins,2
Ghent-Sint-Pieters,3
Namur,3
Ottignies,3
```

The sub-select names the links, its first two columns their ends; `path:predicate ex:next`
would follow a predicate instead. `path:mode "simple"` lists every path that visits no station
twice.

With neither, the search follows every link between two resources, whatever its predicate,
straight from the indexes. Between one source and one target it searches from both ends at
once, so it stays fast on a large dataset. `path:exceptPredicate` leaves predicates out:
without it, `rdf:type` would join any two stations through `ex:Station`.

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX path: <http://w3id.org/tripletrail/path#>
PREFIX rdf:  <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
SELECT ?step ?from ?edge ?to WHERE {
  SERVICE <http://w3id.org/tripletrail/path> {
    [] path:source ex:BXN ; path:target ex:ANT ; path:direction "both" ;
       path:exceptPredicate rdf:type ;
       path:step ?step ; path:from ?from ; path:edge ?edge ; path:to ?to .
  }
}
ORDER BY ?step
```

<!-- test: output -->
```text
step,from,edge,to
1,https://example.org/rail#BXN,https://example.org/rail#from,https://example.org/rail#S03
2,https://example.org/rail#S03,https://example.org/rail#to,https://example.org/rail#MEC
3,https://example.org/rail#MEC,https://example.org/rail#from,https://example.org/rail#S04
4,https://example.org/rail#S04,https://example.org/rail#to,https://example.org/rail#ANT
```

Each step is in the direction walked: the section `S03` runs from Brussels-North, so the first
step follows `ex:from` backwards. The Explore page draws its paths this way. See
[paths over any predicates](../routing.md#paths-over-any-predicates).

When you don't know the target, give a condition instead and ask for the nearest ends that
meet it. The target is a variable bound by a sub-select, here every station, and `path:nearest 2`
keeps the two nearest: from the section `S05`, the stations at its ends. The search stops as soon as it has them, so the rest of a large network
is never read:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX path: <http://w3id.org/tripletrail/path#>
PREFIX rdf:  <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station ?hops WHERE {
  SERVICE <http://w3id.org/tripletrail/path> {
    [] path:source ex:S05 ; path:target ?end ; path:direction "both" ;
       path:exceptPredicate rdf:type ; path:nearest 2 ; path:length ?hops .
    { SELECT ?end WHERE { ?end a ex:Station } }
  }
  ?end rdfs:label ?station .
}
ORDER BY ?hops ?station
```

<!-- test: output -->
```text
station,hops
Brussels-North,1
Leuven,1
```

Any pattern over the variable works as the condition: a class, a predicate it must have
(`?end ex:operatedBy []`). Full-text search is not allowed inside a `SERVICE`, so a full-text
match goes in a sub-select before it, which gives the target its values the same way. The
nearest place whose name holds a word starting with "brussel", from the section `S05`:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX path: <http://w3id.org/tripletrail/path#>
PREFIX rdf:  <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX tt:   <http://w3id.org/tripletrail/fn#>
SELECT ?place ?hops WHERE {
  { SELECT ?end WHERE { ?end tt:search "brussel*" } }
  SERVICE <http://w3id.org/tripletrail/path> {
    [] path:source ex:S05 ; path:target ?end ; path:direction "both" ;
       path:exceptPredicate rdf:type ; path:nearest 1 ; path:length ?hops .
  }
  ?end rdfs:label ?place .
}
```

<!-- test: output -->
```text
place,hops
Brussels-North,1
```

`path:predicate` keeps the walk to some links. When several ends tie at the last
distance kept, which of them come is not specified; sort the rows to make it stable.

## Faster on big networks

The network is built from the edge query on the first call and kept in memory until the data
changes, so later calls only search. On a national network, add `tt:engine "ch"` to answer
shortest paths from a contraction hierarchy, in about a millisecond. A network can also be
named once in the data and used by its IRI (`tt:network`); see
[named networks](../routing.md#named-networks).

## What you learnt

- Routing functions run in `SERVICE <http://w3id.org/tripletrail/pgr>` with pgRouting's names,
  on an edge sub-select projecting `?id ?source ?target ?cost`.
- The cost decides what "best" means: length, time, or anything you can compute.
- `pgr_dijkstraCostMatrix` with one set of `pgr:start_vid`s gives the cost between every pair.
- `tt:alternativeRoutes` returns several routes that differ from each other.
- `tt:routeBlockers` says which edges and rules are in the way when there is no route.
- `tt:constraint` on `?c_…` columns keeps a route to the edges a train may use.
- `pgr:start_vid ?s` with `?s` bound by the pattern before routes from every vertex it finds,
  in one search.
- `tt:routeGeometry` returns the route as a line for a map.
- Bounded paths such as `{1,2}` and the `path:` SERVICE count steps over any links.
- A place given as a kilometre along a line is found with the `tt:` kilometre functions, in
  [kilometres along a line](04-spatial.md#kilometres-along-a-line).

The reference lists all of pgRouting's functions and what TripleTrail adds: time-dependent and
multi-criteria routing, turn restrictions, vehicle routing, isochrones and network checks.
See [routing](../routing.md).

Next: [check and enrich data](06-validation-and-reasoning.md).
