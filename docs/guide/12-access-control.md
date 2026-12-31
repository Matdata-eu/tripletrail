# 12. Access control

Out of the box, `tripletrail serve` listens only on your own machine (`127.0.0.1`) and anyone who
reaches it may read and write. Before others can reach it, decide who may do what. There are
three levels; pick the simplest one that fits.

| You need | Use |
|---|---|
| Everyone may read; only your scripts write | two tokens |
| People and programs each with their own key, some writing, some only reading | API keys and groups |
| Per dataset or per graph: who reads and who writes, or rows hidden from some | policies |

## Level 1: two tokens

`--update-token` guards every write (SPARQL updates and Graph Store uploads), and
`--admin-token` guards the admin API under `/$/` (creating, deleting and backing up datasets).
Queries stay open:

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --update-token s3cret --admin-token adm1n
```

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:7878/ds/update \
  --data-urlencode 'update=INSERT DATA { <urn:example:a> <urn:example:b> 1 }'
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:7878/ds/update \
  -H 'Authorization: Bearer s3cret' \
  --data-urlencode 'update=INSERT DATA { <urn:example:a> <urn:example:b> 1 }'
```

<!-- test: output -->
```text
401
200
```

Without the token the write is refused (`401`); with it, it is done. Use long random tokens,
and give them through environment variables (`TRIPLETRAIL_UPDATE_TOKEN`,
`TRIPLETRAIL_ADMIN_TOKEN`) or secrets rather than on the command line. The web UI asks for the
admin token when a change needs it.

## Level 2: API keys and groups

In the web UI, the key button at the top right then takes your API key. Every page shows what
that key may read: without one, the **Datasets** page lists the datasets that are open to anyone.
On a server closed to callers without a key (`"anonymous": false`), the web UI opens too and asks
for your key first.

An auth configuration file gives each person or program a key of its own. The file stores
only a key's SHA-256 hash, which `tripletrail hash-key` prints:

<!-- test: run -->
```sh
tripletrail hash-key reader-secret-1
tripletrail hash-key writer-secret-2
```

<!-- test: output -->
```text
baa1aadafabc6fa591820f3e8f2970ad6fe813c5e09804eb932059684b9b8478
b9f571a529bd6992b1eec384ba20cf9be4fb2f854049cb180b7a13976f11019f
```

(Without an argument it reads the key from standard input, which keeps it out of your shell
history.) Each key names an agent, an IRI for who holds it, and its groups. Save as
`auth.json`:

<!-- test: file auth.json -->
```json
{
  "auth": {
    "anonymous": true,
    "apiKeys": [
      { "sha256": "b9f571a529bd6992b1eec384ba20cf9be4fb2f854049cb180b7a13976f11019f",
        "agent": "https://example.org/people/ann", "groups": ["planners"] },
      { "sha256": "baa1aadafabc6fa591820f3e8f2970ad6fe813c5e09804eb932059684b9b8478",
        "agent": "https://example.org/people/bob" }
    ],
    "users": [
      { "name": "carol", "groups": ["planners"],
        "password": "$pbkdf2-sha256$600000$Xxwqnot9PE9qDhssPU5fYA$jlMK./TqSeTJ36OpwHNG7Zzasd22YFlKPsSDCv0UW3E" }
    ]
  },
  "datasets": {
    "ds": { "policies": ["ds-policies.ttl"] }
  }
}
```

A caller sends its key as `Authorization: Bearer <key>` (or `X-API-Key: <key>`).
`"anonymous": true` lets callers without a key in too, as nobody in particular. Without
policies, everyone identified may read, the groups `tripletrail:writer` and `tripletrail:admin` may
write, and `tripletrail:admin` may administer. Keys can also expire: one with
`"expires": "2027-06-30"` works through 30 June, until midnight UTC, and one with
`"expires": "2027-06-30T17:00:00+02:00"` until that moment. They can be limited to some datasets
too (`"datasets": ["rail"]`). A key of `tripletrail:admin` with such a limit administers those
datasets only: the Access page and the settings of the whole server need an admin without one.

The **Access** page of the web UI lists the keys, makes new ones and revokes them. It keeps the last
key or user of `tripletrail:admin` without a limit to datasets, so that somebody can always manage access. When no admin key is
left all the same, for example because the last one was lost, get back in on the server: add a key
of the group `tripletrail:admin` to the file (its hash comes from `tripletrail hash-key`). The
server reads the file again within a second.

People can also sign in with a user name and password, as on Fuseki, sent with HTTP Basic
(`curl -u`, a browser's sign-in prompt, SPARQLWrapper's `setCredentials`). The `users` entry
above is Carol, a planner. The file holds only a hash of her password, which
`tripletrail hash-password` prints (each time a different one, with a new random salt):

```sh
tripletrail hash-password carol-secret-3
```

A user's agent is `urn:sparql-guard:user:` and the name, unless the entry gives an `agent`.
Users can also expire and be limited to datasets, as keys can. `tripletrail import-shiro
shiro.ini` turns the users of a Fuseki `shiro.ini` into `users` entries: Shiro's
`$shiro1$` hashes are kept as they are, passwords written in the clear are hashed, and roles
become groups (`admin` becomes `tripletrail:admin`). Passwords are sent with every request, so
serve over HTTPS ([chapter 13](13-production.md)).

Behind a reverse proxy that signs people in (oauth2-proxy, an ingress with external
authentication), the configuration can trust the user and groups headers the proxy sets
instead: see [authentication](../server.md#authentication).

## Level 3: policies per dataset

The `datasets` part of `auth.json` names policy files for a dataset. A policy says which
agents or groups it applies to and what they may do, in the
[sparql-guard](https://matdata-eu.github.io/sparql-guard/) vocabulary. Save as
`ds-policies.ttl`: anyone may read, and the planners write:

<!-- test: file ds-policies.ttl -->
```turtle
@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
@prefix ex: <https://example.org/policies/> .

ex:Readers  a sg:Policy ; sg:agent sg:Anyone ;     sg:readAllGraphs true .
ex:Planners a sg:Policy ; sg:group "planners" ;    sg:writeAllGraphs true .
```

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --auth-config auth.json
```

Now an anonymous caller, Bob and Ann each try a query and an update:

<!-- test: run -->
```sh
for key in "" reader-secret-1 writer-secret-2; do
  auth=(); [ -n "$key" ] && auth=(-H "Authorization: Bearer $key")
  query=$(curl -s -o /dev/null -w '%{http_code}' "${auth[@]}" http://localhost:7878/ds/query \
    --data-urlencode 'query=ASK { ?s ?p ?o }')
  update=$(curl -s -o /dev/null -w '%{http_code}' "${auth[@]}" http://localhost:7878/ds/update \
    --data-urlencode 'update=INSERT DATA { <urn:example:a> <urn:example:b> 1 }')
  echo "${key:-anonymous}: query $query, update $update"
done
```

<!-- test: output -->
```text
anonymous: query 200, update 401
reader-secret-1: query 200, update 403
writer-secret-2: query 200, update 200
```

Everyone reads. The anonymous caller is asked to identify itself (`401`); Bob is known but not
allowed to write (`403`); Ann, a planner, writes.

Carol signs in with her password, and is a planner too; a wrong password is refused:

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' -u carol:carol-secret-3 http://localhost:7878/ds/update \
  --data-urlencode 'update=INSERT DATA { <urn:example:a> <urn:example:b> 2 }'
curl -s -o /dev/null -w '%{http_code}\n' -u carol:wrong http://localhost:7878/ds/query \
  --data-urlencode 'query=ASK { ?s ?p ?o }'
```

<!-- test: output -->
```text
200
401
```

Policies go further:

- `sg:readGraph <g>` and `sg:writeGraph <g>` grant single named graphs: a partner sees only
  the graph made for them, and the rest of the dataset looks empty to them. They may still
  call the `st:` service ([chapter 4](04-spatial.md)), routing ([chapter 5](05-routing.md)),
  path search and the window service, which read only their graphs, in queries and in
  updates; other services are refused to them.
- `sg:visibleIf` and `sg:hideProperties` hide resources or properties that a SHACL shape
  describes, inside every query, map tile and API answer (next section; TripleTrail Enterprise).
- Once one dataset has policies, datasets without any are closed to all but admins.

### Keys that may only add

A program that records events, such as readings or inspections, should add to the data and
never change or remove what is there. `sg:appendAllGraphs true` (or `sg:appendGraph <g>` for
one graph) allows exactly that: the caller may add triples, and every request that may
delete or replace some is refused as a whole. Adding does not let a caller read, so a
program that looks up what it links to gets both grants. Save as `recorder-policies.ttl`:

<!-- test: file recorder-policies.ttl -->
```turtle
@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
@prefix ex: <https://example.org/policies/> .

ex:Recorders a sg:Policy ; sg:group "recorders" ;
  sg:readAllGraphs true ; sg:appendAllGraphs true .
```

and as `recorder-auth.json`, with a key for the recording program (`tripletrail hash-key
recorder-secret-4`):

<!-- test: file recorder-auth.json -->
```json
{
  "auth": {
    "apiKeys": [
      { "sha256": "1192cd6ed094c3c3b633d1d1e9d368cd599e1870a0d9571b9cf05f7aa4ac8e17",
        "agent": "https://example.org/programs/recorder", "groups": ["recorders"] }
    ]
  },
  "datasets": {
    "ds": { "policies": ["recorder-policies.ttl"] }
  }
}
```

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --auth-config recorder-auth.json
```

The program reads, and adds a reading:

<!-- test: run -->
```sh
key=(-H "Authorization: Bearer recorder-secret-4")
curl -s -o /dev/null -w 'query %{http_code}\n' "${key[@]}" http://localhost:7878/ds/query \
  --data-urlencode 'query=ASK { ?s ?p ?o }'
curl -s -o /dev/null -w 'insert %{http_code}\n' "${key[@]}" http://localhost:7878/ds/update \
  --data-urlencode 'update=INSERT DATA { <urn:example:reading-1> <urn:example:value> 42 }'
```

<!-- test: output -->
```text
query 200
insert 200
```

Removing or replacing is refused, and nothing is applied:

<!-- test: run -->
```sh
key=(-H "Authorization: Bearer recorder-secret-4")
curl -s -w ' (%{http_code})\n' "${key[@]}" http://localhost:7878/ds/update \
  --data-urlencode 'update=DELETE DATA { <urn:example:reading-1> <urn:example:value> 42 }'
curl -s -o /dev/null -w 'graph store PUT %{http_code}\n' "${key[@]}" -X PUT \
  -H 'Content-Type: text/turtle' --data '<urn:example:a> <urn:example:b> 1 .' \
  'http://localhost:7878/ds/data?graph=urn:example:readings'
curl -s -o /dev/null -w 'graph store POST %{http_code}\n' "${key[@]}" -X POST \
  -H 'Content-Type: text/turtle' --data '<urn:example:a> <urn:example:b> 1 .' \
  'http://localhost:7878/ds/data?graph=urn:example:readings'
```

<!-- test: output -->
```text
The update may remove triples from the default graph, to which you may only add (use INSERT DATA or INSERT … WHERE, without DELETE, CLEAR, DROP, COPY or MOVE) (403)
graph store PUT 403
graph store POST 201
```

`INSERT … WHERE`, `CREATE` and `ADD` add, so they are allowed. `DELETE`, `CLEAR`,
`DROP`, `COPY` and `MOVE` are refused, and so are a Graph Store `PUT` or `DELETE`, and a REST
`PATCH`, `PUT` or `DELETE` of a record ([chapter 10](10-maps-and-apis.md)): such a key creates
records. The policy can mix the grants, for example `sg:writeGraph` on a working graph and
`sg:appendGraph` on a log.

### Admins of a group of datasets

On a server that several applications share, each application often rebuilds its own data:
it loads into a fresh dataset, points an alias at it, and drops the old one. A key in
`tripletrail:admin` could do that, but it could also drop everyone else's data. A name
pattern in the configuration's `datasets` gives the application exactly its own datasets: a
name ending in `*` covers every dataset whose name starts with the rest, and an alias of one. Save as
`builder-auth.json`, with a key for the application (`tripletrail hash-key
net-builder-secret`):

<!-- test: file builder-auth.json -->
```json
{
  "auth": {
    "apiKeys": [
      { "sha256": "118fcd86048279b35a3527d0210a6b48a525068729af47590b691adc68f739bd",
        "agent": "https://example.org/programs/net-builder", "groups": ["net-builders"],
        "datasets": ["net*"] }
    ]
  },
  "datasets": {
    "net*": { "admins": ["net-builders"] }
  }
}
```

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --auth-config builder-auth.json
```

The application makes `net-1` and an alias `net` for it, then builds `net-2`, swaps the
alias and drops `net-1`:

<!-- test: run -->
```sh
key=(-H "Authorization: Bearer net-builder-secret")
admin=http://localhost:7878/\$
curl -s -o /dev/null -w 'create net-1 %{http_code}\n' "${key[@]}" -X POST "$admin/datasets?name=net-1&dbType=mem"
curl -s -o /dev/null -w 'alias net %{http_code}\n' "${key[@]}" -X POST "$admin/datasets?name=net&alias-of=net-1"
curl -s -o /dev/null -w 'create net-2 %{http_code}\n' "${key[@]}" -X POST "$admin/datasets?name=net-2&dbType=mem"
curl -s -o /dev/null -w 'swap %{http_code}\n' "${key[@]}" -X POST "$admin/datasets/net/swap?to=net-2"
curl -s -o /dev/null -w 'drop net-1 %{http_code}\n' "${key[@]}" -X DELETE "$admin/datasets/net-1"
```

<!-- test: output -->
```text
create net-1 200
alias net 200
create net-2 200
swap 200
drop net-1 200
```

The key also reads the figures and the limits of its datasets, so the Datasets page works for it:

<!-- test: run -->
```sh
key=(-H "Authorization: Bearer net-builder-secret")
admin=http://localhost:7878/\$
curl -s -o /dev/null -w 'stats net-2 %{http_code}\n' "${key[@]}" "$admin/stats/net-2"
curl -s -o /dev/null -w 'limits net-2 %{http_code}\n' "${key[@]}" "$admin/limits/net-2"
curl -s -o /dev/null -w 'stats ds %{http_code}\n' "${key[@]}" "$admin/stats/ds"
```

<!-- test: output -->
```text
stats net-2 200
limits net-2 200
stats ds 404
```

Everything outside the pattern is refused: a dataset of another name, pointing the alias at
another dataset, dropping one, and the server-wide pages such as the Access API:

<!-- test: run -->
```sh
key=(-H "Authorization: Bearer net-builder-secret")
admin=http://localhost:7878/\$
curl -s -o /dev/null -w 'create geo-1 %{http_code}\n' "${key[@]}" -X POST "$admin/datasets?name=geo-1&dbType=mem"
curl -s -o /dev/null -w 'swap to ds %{http_code}\n' "${key[@]}" -X POST "$admin/datasets/net/swap?to=ds"
curl -s -o /dev/null -w 'drop ds %{http_code}\n' "${key[@]}" -X DELETE "$admin/datasets/ds"
curl -s -o /dev/null -w 'access %{http_code}\n' "${key[@]}" "$admin/access"
```

<!-- test: output -->
```text
create geo-1 403
swap to ds 403
drop ds 403
access 403
```

A pattern is a plain prefix: `net*` would also cover a `network` dataset of someone else.
When such names exist, use `net-*` and give the alias `net` an entry of its own,
`"net": {"admins": ["net-builders"]}`. An alias needs its admins to administer the dataset it
points to as well, so an alias that a server admin points elsewhere gives the builder nothing. A
pattern counts for an alias by the dataset it points to, for its admins, its policies and the
`datasets` of a key.
A dataset's own entry in `datasets` wins over a pattern, and a longer pattern over a shorter
one, so `"net-archive": {"admins": ["archivists"]}` keeps that one dataset from the builder.
The pattern's `policies` and `shapeEditors` apply to its datasets in the same way, and the
Access page shows the pattern as a row of its own, with how many datasets it covers and its admins.

## Rows hidden from some callers

Row-level policies are a feature of **TripleTrail Enterprise** (see
[enterprise](../enterprise.md)): the open build refuses to start with a policy file that has
row rules, rather than show what they would hide. An enterprise server keeps enforcing them
when its licence lapses; only changing them then needs a licence that covers `row-policies`.

Say Bob is a contractor who maintains lines 25 and 36: he should see only their sections, and
change only those of line 25. A row rule names a SHACL shape: `sg:visibleIf` hides every
target of the shape that does not conform to it, and `sg:editableIf` lets the caller change
only the targets that conform. The shapes go in the same file. Save as `rows-policies.ttl`:

<!-- test: enterprise file rows-policies.ttl -->
```turtle
@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <https://example.org/rail#> .
@prefix pol: <https://example.org/policies/> .

pol:Planners a sg:Policy ; sg:group "planners" ; sg:readAllGraphs true ; sg:writeAllGraphs true .
pol:Contractor a sg:Policy ; sg:agent <https://example.org/people/bob> ;
  sg:readAllGraphs true ; sg:writeAllGraphs true ;
  sg:visibleIf ex:Lines25And36 ; sg:editableIf ex:Line25 .

ex:Lines25And36 a sh:NodeShape ; sh:targetClass ex:Section ;
  sh:property [ sh:path ex:line ; sh:in ( "25" "36" ) ] .
ex:Line25 a sh:NodeShape ; sh:targetClass ex:Section ;
  sh:property [ sh:path ex:line ; sh:hasValue "25" ] .
```

Point the dataset at it, and give yourself an admin key (`admin-secret-3`) for the last step.
Save as `rows-auth.json`:

<!-- test: enterprise file rows-auth.json -->
```json
{
  "auth": {
    "apiKeys": [
      { "sha256": "b9f571a529bd6992b1eec384ba20cf9be4fb2f854049cb180b7a13976f11019f",
        "agent": "https://example.org/people/ann", "groups": ["planners"] },
      { "sha256": "baa1aadafabc6fa591820f3e8f2970ad6fe813c5e09804eb932059684b9b8478",
        "agent": "https://example.org/people/bob" },
      { "sha256": "57ed99c004d0a5fedec135055639665edd3c73129a2d235e89ae25cd12efe880",
        "agent": "https://example.org/people/you", "groups": ["tripletrail:admin"] }
    ]
  },
  "datasets": {
    "ds": { "policies": ["rows-policies.ttl"] }
  }
}
```

<!-- test: enterprise serve -->
```sh
tripletrail serve --load network.ttl --auth-config rows-auth.json
```

SHACL was made to check data, so most of its conditions let a missing value pass. `sh:in`,
`sh:maxInclusive`, `sh:datatype` and the like only judge the values that are there: a section
with no `ex:line` at all conforms to `ex:Lines25And36`, and Bob would see it. Every section
here has a line. Where some may not, ask for a value too, with `sh:minCount 1` in the same
property shape; `sh:hasValue` needs its value to be there anyway.

Ann and Bob count the sections:

<!-- test: enterprise run -->
```sh
for key in writer-secret-2 reader-secret-1; do
  curl -s -H "Authorization: Bearer $key" -H 'Accept: text/csv' http://localhost:7878/ds/query \
    --data-urlencode 'query=SELECT (COUNT(*) AS ?sections) { ?s a <https://example.org/rail#Section> }'
done
```

<!-- test: enterprise output -->
```text
sections
12
sections
3
```

Ann sees all twelve; Bob sees the three sections of lines 25 and 36, and every query he sends
(joins, counts, paths, map tiles, the OGC API) works on that view: the other sections are not
there for him. The stations stay visible, as the shapes target sections only.

Full-text search works for him too, on what he sees: the index he searches holds only the
labels of his view, and ranks them as a store holding only those would.

<!-- test: enterprise run -->
```sh
curl -s -H 'Authorization: Bearer reader-secret-1' -H 'Accept: text/csv' http://localhost:7878/ds/query \
  --data-urlencode 'query=SELECT ?station { ?station <http://w3id.org/tripletrail/fn#search> "brussels" } ORDER BY ?station'
```

<!-- test: enterprise output -->
```text
station
https://example.org/rail#BXC
https://example.org/rail#BXN
https://example.org/rail#BXS
```

Routing ([chapter 5](05-routing.md)) and the other built-in services (`st:`, the window
service, path search) read his view too. The shortest way from Mechelen to Leuven is section
S06 for Ann; Bob does not see it, so his route goes through Brussels-North:

<!-- test: enterprise run -->
```sh
for key in writer-secret-2 reader-secret-1; do
  curl -s -H "Authorization: Bearer $key" -H 'Accept: text/csv' http://localhost:7878/ds/query \
    --data-urlencode 'query=PREFIX ex: <https://example.org/rail#>
PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?seq ?station ?km {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstra ; pgr:start_vid ex:MEC ; pgr:end_vid ex:LV ;
       pgr:directed false ; pgr:seq ?seq ; pgr:node ?node ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost } }
  }
  ?node rdfs:label ?station
} ORDER BY ?seq'
done
```

<!-- test: enterprise output -->
```text
seq,station,km
1,Mechelen,0
2,Leuven,24
seq,station,km
1,Mechelen,0
2,Brussels-North,20
3,Leuven,50
```

A `SERVICE` other than these is refused to him, as is one of them called inside another.

RDF 1.2 statements about statements keep to his view as well: a triple term `<<( s p o )>>`
whose triple he may not see is hidden from him, and so is every reifier or annotation that
names it.

Now Bob raises the speed of section S03 (line 25), then of S05 (line 36), then tries to move
S03 to another line:

<!-- test: enterprise run -->
```sh
speed() {
  curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer reader-secret-1' \
    http://localhost:7878/ds/update --data-urlencode "update=PREFIX ex: <https://example.org/rail#>
      DELETE { $1 } INSERT { $2 } WHERE { $1 }"
}
speed 'ex:S03 ex:maxSpeed ?v' 'ex:S03 ex:maxSpeed 200'
speed 'ex:S05 ex:maxSpeed ?v' 'ex:S05 ex:maxSpeed 200'
speed 'ex:S03 ex:line ?l' 'ex:S03 ex:line "50A"'
```

<!-- test: enterprise output -->
```text
200
403
403
```

The first update is done. S05 he may see but not change (`403`, `sg:editableIf`), and moving
S03 to line 50A would take it out of his own view, which is refused too: an update may not
hide what it touches from the one who sends it. A refused update changes nothing. What Bob
cannot see he cannot change either: a `DELETE` matches only the rows he sees, and writing
about a hidden section is refused.

Bob reads his own writes at once. What someone else writes reaches him once the server has
worked out again what his rules hide, which it does in the background: on a large dataset his
queries are answered, for as long as that takes for his rules, from the data as it was before
that write, never showing him
anything his rules hide (see [row rules](../server.md#dataset-access-with-policies)).

To find out why someone does not see a resource, a server admin asks the access explain page:

<!-- test: enterprise run -->
```sh
curl -s -H 'Authorization: Bearer admin-secret-3' \
  'http://localhost:7878/$/access/datasets/ds/explain?agent=https://example.org/people/bob&resource=https://example.org/rail%23S01'
```

<!-- test: enterprise output contains -->
```text
"hiddenBy":["<https://example.org/rail#Lines25And36>"]
"notEditableBy":["<https://example.org/rail#Line25>"]
"visible":false
```

The answer (a longer JSON object; these are parts of it) says that S01 is hidden from Bob by
`ex:Lines25And36`, and that `ex:Line25` would also keep him from changing it. Add `query=`
to see, for each pattern of a query, how many matches there are and how many Bob sees.
Admins, and callers whose policies have no row rules, see everything.

### Try a rule before you save it

Should Bob see only line 25? Before anything is saved, a server admin can ask what a changed
policy would hide from him. The preview takes the policy as the Access page writes it, here
with `ex:Line25` as its `sg:visibleIf` too, and applies it to a copy of the policy file in
memory:

<!-- test: enterprise run -->
```sh
curl -s -H 'Authorization: Bearer admin-secret-3' -H 'Content-Type: application/json' \
  'http://localhost:7878/$/access/datasets/ds/preview' --data '{
    "agent": "https://example.org/people/bob",
    "policy": { "id": "https://example.org/policies/Contractor",
      "agents": ["https://example.org/people/bob"], "writeAllGraphs": true,
      "rowRules": [ { "rule": "sg:visibleIf", "shape": "https://example.org/rail#Line25" },
                    { "rule": "sg:editableIf", "shape": "https://example.org/rail#Line25" } ] } }'
```

<!-- test: enterprise output contains -->
```text
"class":"https://example.org/rail#Section","hidden":["https://example.org/rail#S01","https://example.org/rail#S02","https://example.org/rail#S05"],"instances":12
"visible":["https://example.org/rail#S03","https://example.org/rail#S04"],"visibleAfter":2,"visibleNow":3
```

For each class, the answer (parts of it are shown) counts the instances, how many Bob sees
now (`visibleNow`) and how many he would see after (`visibleAfter`): two sections instead of
three, S03 and S04 of line 25. The stations do not change. For the first classes it gives
examples of what would be hidden and visible, and how many of the instances it judged he
could change (`sampledEditable`). Nothing is written: the rules in force stay until the
policy is saved. `shapes` in the body adds or
replaces shapes the same way, as `[{"id", "turtle"}]`.

A rule may also ask for one condition out of several. Should Bob see line 25, and also the
sections without overhead wires, whatever their line? The conditions to choose from go in an
`sh:or` list, each as a shape of its own with one property:

<!-- test: enterprise run -->
```sh
curl -s -H 'Authorization: Bearer admin-secret-3' -H 'Content-Type: application/json' \
  'http://localhost:7878/$/access/datasets/ds/preview' --data '{
    "agent": "https://example.org/people/bob",
    "shapes": [ { "id": "https://example.org/rail#Line25OrDiesel", "turtle":
      "ex:Line25OrDiesel a sh:NodeShape ; sh:targetClass ex:Section ; sh:or ( [ sh:property [ sh:path ex:line ; sh:hasValue \"25\" ] ] [ sh:property [ sh:path ex:electrified ; sh:hasValue false ] ] ) ." } ],
    "policy": { "id": "https://example.org/policies/Contractor",
      "agents": ["https://example.org/people/bob"], "writeAllGraphs": true,
      "rowRules": [ { "rule": "sg:visibleIf", "shape": "https://example.org/rail#Line25OrDiesel" },
                    { "rule": "sg:editableIf", "shape": "https://example.org/rail#Line25" } ] } }'
```

<!-- test: enterprise output contains -->
```text
"visible":["https://example.org/rail#S03","https://example.org/rail#S04","https://example.org/rail#S12"],"visibleAfter":3
```

He would see S03 and S04 of line 25, and S12, the one section of the network that is not
electrified. Conditions outside the `sh:or` list must all hold as well, so a rule can ask for
"every one of these, and one of those".

On the **Access** page, the **Row rules** section of a dataset does the same without Turtle.
It lists the rules of each policy with their shapes. **Add or change a row rule** builds a new
one:

1. Choose the policy and the kind of rule: *Show only when* (`sg:visibleIf`), *Edit only
   when* (`sg:editableIf`) or *Hide these properties* (`sg:hideProperties`).
2. Choose the class from the data, or **only the resources I name** and their IRIs. Then add
   conditions on its properties, as the table below has them. A path of several properties is
   written with ` / ` between them, and `^` before a property follows it backwards:
   `^http://example.org/manages` goes from a depot to who manages it. The conditions under **All of
   these** must all hold; **Add an "any of" group** adds a group of which one condition or more
   must hold, as the `sh:or` above, and **Add a "none of" group** one of which none may hold.
   **Add another shape to meet** asks that a resource also meets another shape of the policy file.
   A group with no condition cannot be saved.
3. Check the shape's Turtle, which you may also edit: see
   [below](#write-the-turtle-yourself). Or choose a shape that is already there,
   under **Use an existing shape** (see [below](#use-a-shape-of-the-dataset)).
4. **Preview** for a caller, then **Save rule**: the shape and the rule go into the policy
   file, as `PUT /$/access/datasets/{ds}/shapes` and `…/policies` write them.

| Condition | In SHACL |
| --- | --- |
| *is the requesting user*, *is* | `sh:hasValue` |
| *is one of* | `sh:in` |
| *is at least*, *is at most* | `sh:minInclusive`, `sh:maxInclusive` |
| *is more than*, *is less than* | `sh:minExclusive`, `sh:maxExclusive` |
| *matches the pattern* (a regular expression that is found in the value; `^BE` for "starts with BE") | `sh:pattern` |
| *meets the shape* | `sh:node` |
| *has a value*, *has no value* | `sh:minCount 1`, `sh:maxCount 0` |

*Is* and *is the requesting user* need one value to match. All others of the first six rows ask it of
every value: a resource with two lines passes *is one of* only when both are in the list. In SHACL a
resource with no value at all passes them too: the page says so, and *has a value* beside them leaves
those resources out. A day compared with dates and times counts from its first moment for *is at
least* and *is less than*, and to its last for *is at most* and *is more than*, in UTC.

For a common rule, choose a template under **Start from** instead, or beside **Add column** when
you add a policy. It says what it hides, asks only for what it needs, with suggestions from the
data, and **Fill in the rule** opens the builder with the answers:

| Template | It asks for | Callers see |
| --- | --- | --- |
| Own records | A property that names the user, such as an owner | The resources that name them |
| By organisation or region | The property, and the organisations or regions | The resources that name one of those or more |
| By status | The property, and the statuses | The resources with one of those or more |
| Hide personal data | The properties to hide | The resources, without those properties |
| Embargo until a date | A date property, and a day | The resources released on or before that day (in UTC, for a date and time) |

Where a template shows only some resources of the class, those without a value for the property
are hidden too. The day of an embargo does not move by itself: change the rule to show more.
What a template makes is an ordinary rule, to preview, save and change as any other.

A value is written as the data has it: an IRI as an IRI, a number as a number, a date as
a date, and a code the data keeps as text, such as the line `"25"` above, as text, so the rule
matches it. The guide's `ex:Line25` and `ex:Lines25And36` open in the builder too.

The builder writes only the SHACL that row rules accept, so a saved rule always loads. To
change a rule, **Edit** beside it in the list (or **Open in the builder** after choosing its
shape) fills the builder with the shape's class, conditions and groups; saving rewrites that
shape, for every rule that uses it.

### Write the Turtle yourself

Under **Turtle** you can edit the shape as text. The page checks it while you type and marks each line
that cannot be saved, with the reason that saving would give: a mistake in the Turtle, or a term that
row rules do not support, such as `sh:closed`. The list below the text says the same, and **Line 4**
there goes to that line. Once you edit the text, the builder no longer writes it, until you choose
**Go back to the builder**, which leaves your edits out.

A shape with more than the builder knows, such as a label or `sh:minCount 2`, opens with **Edit** as
Turtle. The builder's fields are not there then, so nothing but your own edits changes it.

### Use a shape of the dataset

**Use an existing shape** lists, with a search by name or class, the shapes of the policy file
and the dataset's own: those of its shape pack, those in its data, and those written on the
[Shapes page](10-maps-and-apis.md#the-shapes-page). A shape that no such rule can have, for example one with
`sh:closed` or one that is deactivated, is there with the reason. The shapes that TripleTrail
generates from the data are not: they say what the data already is.

A shape of the policy file is used as it is. One of the dataset's is **copied** into the policy
file, with what it refers to and a note of its source (`prov:wasDerivedFrom`). People change the
dataset's shapes to validate data, and that must not decide who sees what, so a later change
to the shape does not change the rule. The list of rules says what became of the source:

- the same as it is now;
- changed: **Show the difference** compares the two, and **Take the dataset's version over**
  opens it in the builder, to preview and save as any other change;
- gone: the rule goes on with the copy.

Read a shape as a rule before you use it. One written for validation often lets a missing value
pass, as above, and the page names the properties for which this one does.

### Policies the sparql-guard proxy also enforces

These files are sparql-guard policies, so the same file can also guard a store through the
[sparql-guard](https://matdata-eu.github.io/sparql-guard/) proxy. The write terms are enforced
only by TripleTrail's engine. The proxy only reads: it loads a policy that has them and ignores
them.

| Term | What TripleTrail does with it |
| --- | --- |
| `sg:editableIf` | A write rule, proposed for the sparql-guard spec: every write must keep to its shape. |
| `sg:writeAllGraphs`, `sg:writeGraph` | Write terms, proposed for the spec: the caller may update the dataset or the graph. |
| `sg:appendAllGraphs`, `sg:appendGraph` | Write terms, proposed for the spec: the caller may add to the dataset or the graph, never remove or replace. |

The **Row rules** section marks *Edit only when* and the rules in force that use it
**TripleTrail only**. Open a mark (click it, or Enter on it) to read why. The shapes themselves
are plain SHACL that both read, transitive paths (`sh:zeroOrMorePath`, `sh:oneOrMorePath`)
included, so a read-only policy built with *Show only when* and *Hide these properties* is plain
sparql-guard. The shapes listing gives the list with each term's reason:

<!-- test: enterprise run -->
```sh
curl -s -H 'Authorization: Bearer admin-secret-3' 'http://localhost:7878/$/access/datasets/ds/shapes'
```

<!-- test: enterprise output contains -->
```text
"label":"sg:editableIf"
```

The files are reloaded when they change, without a restart. The **Access** page of the web UI
(`/$/ui/access`) edits the same files: a matrix of graphs and groups, API keys created and
revoked, the users who sign in with a password and the admins of each dataset (both changed in
the configuration file), **View as** someone else to check what they see, and a history of every change that
can be restored. **Create an API key** offers the groups and datasets the server knows while you
type; a key for another name is made too, with a note below it that names what nothing knows yet,
so a typing mistake shows at once.

While you view as someone, the query page, the map, the graph explorer, **Records**, **Search** and
the search box show their view, under a banner that names them. Records and Search then offer no
editing, adding or importing, also where that person may change the data. Describe pages still show
your own view.

On a server started without `--auth-config`, the page says that access control is off and links to
this chapter.

### A part for everyone, all of it for your staff

The rules of all policies that apply to a caller hold together, and `sg:Anyone` is everyone, also
those who signed in. So a row rule on a policy for `sg:Anyone` hides the same rows from your staff,
whatever their own policy allows; only server admins see past it. There is no rule for callers
who did not sign in alone.

To show the public a part, put that part in a graph (or a dataset) of its own and grant everyone
only that. This needs no row rules, so it works in the open build too. Save as
`public-policies.ttl`:

<!-- test: file public-policies.ttl -->
```turtle
@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
@prefix pol: <https://example.org/policies/> .

pol:Public a sg:Policy ; sg:agent sg:Anyone ;
  sg:readGraph <https://example.org/graphs/published> .
pol:Staff a sg:Policy ; sg:group "planners" ; sg:readAllGraphs true ; sg:writeAllGraphs true .
```

and as `public-auth.json`, with Ann's key:

<!-- test: file public-auth.json -->
```json
{
  "auth": {
    "anonymous": true,
    "apiKeys": [
      { "sha256": "b9f571a529bd6992b1eec384ba20cf9be4fb2f854049cb180b7a13976f11019f",
        "agent": "https://example.org/people/ann", "groups": ["planners"] }
    ]
  },
  "datasets": {
    "ds": { "policies": ["public-policies.ttl"] }
  }
}
```

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --auth-config public-auth.json
```

Ann publishes the sections of line 25, then she and an anonymous caller count what they see:

<!-- test: run -->
```sh
curl -s -o /dev/null -w 'publish %{http_code}\n' -H 'Authorization: Bearer writer-secret-2' \
  http://localhost:7878/ds/update --data-urlencode 'update=PREFIX ex: <https://example.org/rail#>
    INSERT { GRAPH <https://example.org/graphs/published> { ?s ?p ?o } }
    WHERE { ?s a ex:Section ; ex:line "25" ; ?p ?o }'
for key in writer-secret-2 ""; do
  auth=(); [ -n "$key" ] && auth=(-H "Authorization: Bearer $key")
  curl -s "${auth[@]}" -H 'Accept: text/csv' http://localhost:7878/ds/query \
    --data-urlencode 'query=SELECT (COUNT(DISTINCT ?s) AS ?sections) {
      { ?s a <https://example.org/rail#Section> } UNION
      { GRAPH ?g { ?s a <https://example.org/rail#Section> } } }'
done
```

<!-- test: output -->
```text
publish 200
sections
12
sections
2
```

Ann sees all twelve sections, the public the two that she published.

## Signing in with your organisation's accounts

Keys and passwords are one more list to keep. With **TripleTrail Enterprise** (a licence that
covers `sso`), callers sign in with the accounts your organisation already has, through an
OpenID Connect provider such as Keycloak or Microsoft Entra ID: a script or app gets an access
token from the provider and sends it as `Authorization: Bearer`. The `oidc` part of the auth
configuration says which provider to trust, and how the token's claims become the caller's
agent and groups. Save as `sso-auth.json`:

<!-- test: enterprise file sso-auth.json -->
```json
{
  "auth": {
    "oidc": {
      "issuers": [{
        "issuer": "https://login.example.org/realms/rail",
        "audience": "tripletrail",
        "agent": "https://example.org/people/{preferred_username}",
        "groups": "groups",
        "groupNames": { "rail-editors": "tripletrail:writer" },
        "browser": {
          "name": "Example Rail",
          "clientId": "tripletrail-ui",
          "redirectUri": "https://tripletrail.example.org/$/sso/callback"
        }
      }]
    }
  }
}
```

Jan, signed in as `jan` and in the provider's group `rail-editors`, is then the agent
`https://example.org/people/jan` with the group `tripletrail:writer`, and policies name him as
they would name the owner of a key. The server's own groups come only through `groupNames`.

<!-- test: enterprise serve -->
```sh
tripletrail serve --load network.ttl --auth-config sso-auth.json
```

A token from any other issuer, for another application (`aud`), expired, or with a signature
that does not check out is refused, with the reason:

<!-- test: enterprise run -->
```sh
token=eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJodHRwczovL2Vsc2V3aGVyZS5leGFtcGxlLm9yZyIsImF1ZCI6InRyaXBsZXRyYWlsIn0.c2ln
curl -s -w '\n%{http_code}\n' -H "Authorization: Bearer $token" http://localhost:7878/ds/query \
  --data-urlencode 'query=ASK {}'
```

<!-- test: enterprise output contains -->
```text
The token's issuer is not trusted here
401
```

The `browser` part lets people sign in to the web UI too: register TripleTrail at the provider
as a web application with the redirect URI above (your server's address and
`/$/sso/callback`). Someone who opens `/$/ui/` is sent to the provider to sign in, comes back
signed in, and the key button at the top shows who they are, with **Sign out**. The browser
keeps only a session cookie that scripts cannot read, and changes made with it must come from
the server's own pages. The tools app at `/~/` signs in the same way, and comes back to the
page that was opened. **Sign out** ends the session at TripleTrail, not at the provider: when
nobody reads anonymously, the tools then show a **You are signed out** page with **Sign in**,
so the provider does not sign the browser straight back in. For shared computers, set
`"signOutAtProvider": true` in `browser`: **Sign out** then also signs the browser out at the
provider, which asks for the password at the next sign-in. Register the address it comes back to
there first; see [signing out at the provider too](../server.md#signing-out-at-the-provider-too).
Without it, sign out at the provider yourself or close the browser. `/$/sso` says which sign-ins there are:

<!-- test: enterprise run -->
```sh
curl -s http://localhost:7878/\$/sso
```

<!-- test: enterprise output contains -->
```text
"name":"Example Rail"
"signedIn":null
```

What to set up at the provider, step by step for Keycloak and for Microsoft Entra ID (the
clients, the audience, and the claims that carry groups), is in the server reference:
[setting up Keycloak](../server.md#setting-up-keycloak) and
[setting up Entra ID](../server.md#setting-up-microsoft-entra-id).

When someone gets other groups than you expect, a server admin sends their token to the
access explain page in the header `X-TripleTrail-Explain-Token`: the answer is what that person
may do, and `token.groupClaims` says which claim gave each group.

The server fetches the provider's signing keys itself, so it must reach the provider. Behind
a proxy, see [outbound calls through a proxy](13-production.md#behind-a-proxy-for-outgoing-calls). Every
setting, with an Entra ID example, is in [single sign-on](../server.md#single-sign-on-oidc).

## Four eyes on access changes

With **TripleTrail Enterprise**, `"review": true` in the auth configuration makes a second admin
approve every change of who may read and write: a policy written or removed, anonymous access,
a restore of the access history, a key for an admin. The admin who makes the change only
proposes it. Two admins, Ann (key `ann-secret`) and Bob (`bob-secret`); save as
`review-auth.json`:

<!-- test: enterprise file review-auth.json -->
```json
{
  "auth": {
    "review": true,
    "apiKeys": [
      { "sha256": "ee8dae49b99a4f8203b217d8274209533399ef04a3643e4a15ddcd8a516b2015",
        "agent": "https://example.org/people/ann", "groups": ["tripletrail:admin"] },
      { "sha256": "9f03ef1533a68d2f506f81ef463c1183a82a6bd40e45613f36e6fe1889cf1b99",
        "agent": "https://example.org/people/bob", "groups": ["tripletrail:admin"] }
    ]
  }
}
```

<!-- test: enterprise serve -->
```sh
tripletrail serve --load network.ttl --auth-config review-auth.json
```

Ann gives the group `planners` read access to the dataset. The answer is `202`, a proposal,
and nothing has changed yet:

<!-- test: enterprise run -->
```sh
curl -s -w '\n%{http_code}\n' -X PUT -H 'Authorization: Bearer ann-secret' \
  http://localhost:7878/\$/access/datasets/ds/policies \
  -d '{"id": "https://example.org/policies/planners", "groups": ["planners"], "readAllGraphs": true}'
```

<!-- test: enterprise output contains -->
```text
"status":"pending"
"proposal":1
202
```

Ann cannot approve it herself (`403`); Bob, who sees it in `GET /$/access/proposals`, can,
and that makes the change:

<!-- test: enterprise run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' -X POST -H 'Authorization: Bearer ann-secret' \
  http://localhost:7878/\$/access/proposals/1/approve
curl -s -X POST -H 'Authorization: Bearer bob-secret' \
  http://localhost:7878/\$/access/proposals/1/approve
```

<!-- test: enterprise output contains -->
```text
403
"status":"approved"
"decidedBy":"https://example.org/people/bob"
```

The access history records the change as Bob's, made on Ann's proposal; `…/reject` drops a
proposal instead. On the **Access** page of the web UI, the pending proposals are listed at
the top with **Approve** and **Reject**, and a change saved there says that it was proposed. Revoking a key, and making a key for someone who is no admin, are not held
back: neither can widen what an admin may do alone. When the proposal is a key for a new
admin, the approver receives that key, so until they hand it over they hold two admin
identities. The built-in `--admin-token` is nobody in particular, so with review on it can
reject but not propose or approve, and no change is accepted while viewing as someone else.

## Before you open the port

- Bind to the network only when access control is on: `--bind 0.0.0.0:7878` listens on every
  interface (the Docker image does). The server refuses to start there with writes or admin
  calls open; with both tokens and no `--auth-config` it starts with the note
  `reads are public; use --auth-config to limit who may read`.
- Serve HTTPS, from a reverse proxy or with `--tls-cert` and `--tls-key`, so keys do not cross
  the network in clear text.
- Set `--cors https://your.app` rather than `--cors` alone.

See [dataset access with policies](../server.md#dataset-access-with-policies) for every term,
and [running it in production](13-production.md) for the rest.

## What you learnt

- `--update-token` and `--admin-token` are the quick way to protect writes and the admin API.
- `--auth-config` gives each person or program a key, an agent and groups.
- Policies decide per dataset, per graph and per resource who reads and who writes.
- A name ending in `*` in `datasets` gives an application's admins a group of datasets of its
  own, to create, swap and drop, and nothing else.
- `sg:visibleIf` hides the resources a shape rejects from every answer; `sg:editableIf` limits
  which of them a caller may change; the explain page says which rule hides what. Row-level
  policies need TripleTrail Enterprise.
- With TripleTrail Enterprise, `auth.oidc` lets callers sign in with your identity provider's
  tokens, whose claims become their agent and groups.

Next: [running TripleTrail in production](13-production.md).
