# 10. Maps and APIs

Not everyone who needs your data writes SPARQL. Out of the box, TripleTrail serves every dataset
as an interactive map, a readable page per resource, a search page, a graph explorer, OGC API Features and vector tiles for GIS
tools, and a JSON REST API and GraphQL for developers. They all work from shapes TripleTrail generates from
the data, so there is nothing to configure; you can refine them later.

Start the server with the sample network:

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl
```

## The tools app: the tools without the admin pages

The web UI at `/$/ui/` is for the people who run the server: datasets, shapes, imports, access,
backups. The people who only read the data need the tools: search, the map, Explore, the
describe pages, queries, the REST API's docs and GraphQL. The tools app serves those at `/~/`, without the admin pages.
`--ui` chooses which the server offers: `admin`, `tools`, `admin,tools` (the default) or `none`.

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --ui admin,tools
```

<http://localhost:7878/~/> opens on a dataset picker and a search box, with the cursor in the
box. Type `Brussels` and press Enter: the stations whose names match are listed, each with
links to its describe page, Explore and the map. Each tool of a dataset has its own address,
and the header links them all:

| Address | Tool |
|---|---|
| `/~/ds/search` | The Search page |
| `/~/ds/map` | The Map page, on the header's dataset (it has no picker of its own) |
| `/~/ds/explore?iri=…` | Explore, from a resource |
| `/~/ds/describe?iri=…` | The resource's describe page, with one row of links to open it in Explore, the map or a query (the page's own **Open in map** and **Explore** step aside for it) |
| `/~/ds/query` | A query editor on the dataset, with its own tabs; the **Geo** tab of its results draws on the Map page's base maps |
| `/~/ds/api` | [The API page](#the-api-page): the dataset's REST API in Swagger UI, where requests can be tried out |
| `/~/ds/graphql` | [The GraphQL page](#the-graphql-page): a GraphQL editor that completes from the dataset's schema, with examples that run as they are |

A dataset that does not exist and one you may not read show the same page, "Not found, or not
for you":

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:7878/~/ds/map
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:7878/~/nope/map
```

<!-- test: output -->
```text
200
404
```

With `--ui tools`, `/` opens the tools app and the admin UI is not served at all: a good choice
for a public server. The describe pages' **Open in map** and **Explore** buttons open the tools
app whenever it is served.

The app's pages and files hold no data, so they open without credentials; the data they show
is asked for as the caller. The datasets it lists come from its public config:

<!-- test: run -->
```sh
curl -s http://localhost:7878/~/config.json | grep -o '"datasets":\[{"alias":false,"alone":false,"mode":"[a-z-]*","name":"ds"'
```

<!-- test: output -->
```text
"datasets":[{"alias":false,"alone":false,"mode":"read-write","name":"ds"
```

Its files are at `/~/assets/` under the server's version and their digest, so a browser keeps
them for a year and fetches new ones after an upgrade.

The tools read what an anonymous caller may read. To read more, or on a server that reads
nothing anonymously (an `--auth-config` with `"anonymous": false`, see
[authentication](../server.md#authentication)), click **Sign in** in the header and paste an API key. The
app asks for it by itself when there is nothing to read without one, when the server refuses a
request for want of one, and again when a key stops working, and you stay on the page you were on. The key is kept in that browser tab
only, until you click **Sign out** or close the tab, and sent only to this server: a query
that MatGUI sends to another endpoint goes without it. Signed in, a describe page's map, its
other RDF formats and its **Download** work with the key too. While you are signed in, MatGUI keeps no
tabs or query history. The tools app has no admin token and no "view as": those are the admin
UI's.

When the server publishes its IRIs as Linked Data (`--base-iri`, see
[Linked Data](../server.md#linked-data)), a browser that opens a resource's IRI gets the tools
app's describe page of it, and the address stays the IRI: links to it, in a mail or another
dataset, open in the app. A resource you follow in it opens at its own IRI too. Programs still
get the data in the format they ask for, and `?format=html` (or the `.html` document) is the
plain describe page.

The tools app is built for WCAG 2.1 AA and checked against it in the light and the dark
theme: names and labels, contrast, visible focus and the page's language. Every control works by
keyboard and shows its focus, and the cursor starts in the search box. The map and the
Explore graph have text beside them for a screen reader and the keyboard. On the Map page,
**Features in view** under the layers lists what is drawn in view, and each one opens
beside the map. On the Explore page, **The graph as a list** under the graph lists the nodes
shown, with their links in and out, and each one opens as a click on it would.

### Configuring the tools app

A file given with `--tools-config` names the app and chooses what it offers: its title, logo,
accent colour, a footer line and links, which datasets it lists (in that order) with which
tools, the one it opens on, and the base maps of its map. Every value is text or an `http(s)`
URL, never HTML:

<!-- test: file tools.yaml -->
```yaml
title: Belgian rail network
footer: Sample data of the TripleTrail guide
links:
  - label: About
    url: https://docs.tripletrail.eu/guide/
datasets:
  - name: ds
    tools: [search, map, explore, describe, query]
default: ds
```

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --ui admin,tools --tools-config tools.yaml
```

A tool that a dataset does not list is gone from the header and the links, and its page answers
as one that does not exist; a dataset that is not listed is not in the app at all. A dataset's
describe pages follow it too: without `map` or `explore` they have no **Open in map** or **Explore**
button. That is
presentation, not access control: the dataset's own endpoints answer as before. The app reads
the result from its config:

<!-- test: run -->
```sh
curl -s http://localhost:7878/~/config.json | grep -o '"site":.*' | grep -o '"title":"[^"]*"'
```

<!-- test: output -->
```text
"title":"Belgian rail network"
```

#### An app of its own for a dataset

A dataset marked `alone: true` gets an app of its own, at its own address, for a team or a
project that should see only that dataset. Its pages show the dataset's name where the picker
was, and their header, the logo and the links lead only to its own tools. The shared app at `/~/`
leaves it out of its picker and never opens on it, so it is reached only by its own link:

<!-- test: file own-apps.yaml -->
```yaml
datasets:
  - name: ds
    alone: true
  - name: sandbox
```

<!-- test: serve -->
```sh
tripletrail serve --dataset ds --dataset sandbox --load network.ttl --ui tools --tools-config own-apps.yaml
```

The app's own address is `http://localhost:7878/~/ds/search`, and its config marks it:

<!-- test: run -->
```sh
curl -s http://localhost:7878/~/config.json | grep -o '"alone":[a-z]*'
```

<!-- test: output -->
```text
"alone":true
"alone":false
```

This too is presentation, not access control: anyone who knows the address opens the app, and
the dataset's endpoints answer as before. To keep a dataset from some readers, give them keys
or policies that leave it out.

#### A shapes profile for the app

When the dataset's shapes are grouped into profiles (use cases, such as one for the public and
one for operations), the tools app can read with one of them: `profile` at the top of the file
is the app's, and a dataset's own `profile` wins over it. Every request the tools make to the
dataset's readers then carries `profile=`, so Search, the Map, Describe and Explore show only the node
shapes in that profile and those in none:

<!-- test: file profile-app.yaml -->
```yaml
profile: https://example.org/rail#Public
datasets:
  - ds
```

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --ui tools --tools-config profile-app.yaml
```

<!-- test: run -->
```sh
curl -s http://localhost:7878/~/config.json | grep -o '"profile":"[^"]*"'
```

<!-- test: output -->
```text
"profile":"https://example.org/rail#Public"
```

The profile must be one the dataset's shapes declare (`a tts:Profile`) or name
(`tts:inProfile`): the tools show the server's error for one they don't. Like the rest of the
file, it changes what the app shows, not what anyone may read.

### A tool on another site

Another site of yours, an intranet or a portal, can show a tool in a frame. Name its origin
with `--frame-ancestors` (several separated by commas, or `TRIPLETRAIL_FRAME_ANCESTORS`):

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --ui tools --frame-ancestors https://intranet.example.org
```

The app's pages and the describe pages then let that site frame them:

<!-- test: run -->
```sh
curl -s -D - -o /dev/null http://localhost:7878/~/ds/map | grep -o "frame-ancestors [^;]*"
```

<!-- test: output -->
```text
frame-ancestors 'self' https://intranet.example.org
```

Add `embed=1` to the address of the tool the frame shows: the view has no header or footer,
and keeps `embed=1` as you move to another tool from it. It reads only what an anonymous caller
may read, and never asks for a key:

```html
<iframe src="https://data.example.org/~/ds/map?embed=1" width="100%" height="600"
        title="The network on a map"></iframe>
```

Without `--frame-ancestors`, only the server's own pages may frame its pages.

### The tools on a web server of your own

The tools app also comes as plain files, for an intranet web server, nginx or Cloudflare Pages,
that read from your TripleTrail server elsewhere. Each release has them as
`tripletrail-tools-<version>.tar.gz`, and `tripletrail tools-bundle` writes them:

<!-- test: run -->
```sh
tripletrail tools-bundle tools --endpoint https://data.example.org
grep -o '"endpoint": "[^"]*"' tools/config.json
```

<!-- test: output contains -->
```text
"endpoint": "https://data.example.org"
```

`config.json` names the server, and you can change it after: the files of the release name none
until you do. Serve the folder at the root of a site; for a path such as `/tools`, write it with
`--base-path /tools`. A deep link (`/ds/map`) needs the web server to answer `index.html` for a
path it does not have: `404.html` is that page for hosts that use one (Cloudflare Pages, GitHub
Pages), and for nginx `try_files $uri /index.html;`.

The server serves the tools app (`--ui tools` or `admin,tools`) and lets the site ask it with
`--cors`, and let it frame the describe pages with `--frame-ancestors`:

```sh
tripletrail serve --location data --ui tools \
  --cors https://tools.example.org --frame-ancestors https://tools.example.org
```

The files check the server's version of the tools API in its `/~/config.json`. Files of another
release that it does not match say so at the top of the page, as they do when the server does
not answer.

## The Map page

<http://localhost:7878/$/ui/map/ds> draws the dataset on OpenStreetMap, a layer per class with
a geometry: here Station and Section.
`/$/ui/map` without a dataset opens the one you looked at last, else the server's
`--default-dataset`, else the first dataset that has something to map. A dataset without a
geometry says so in its Layers panel and links to the datasets that have layers.

- **Counts**: the number beside a layer is how many of its features the map draws under the
  layer's filters and the drawn area, whether its filter panel is open or not. Features without
  a geometry are not in it: when there are any, and no area is drawn, the line under the layer
  says how many, as "· 2 without a location". While a count is made again, the one before shows
  dimmed, and a count that failed shows "–" with the error as its tooltip. So does a layer
  too large to count within the dataset's query memory while the others are counted (a search
  with every layer on, under a small `--query-memory`): the other layers keep their counts.
- **Filters**: each layer has facets for its properties with counts (electrified, maximum
  speed), and a range for numbers (length).
- **Overview**, at the top left of the map, opens a summary of what the layers shown hold in
  the map's view, under the filters, the area and the time: how many features of each layer,
  how many per value of its facets (the most frequent first), and the span of its numbers and
  dates. A filter on a property counts for that property too: with a length from 20 km, its
  span starts there. The numbers in the filter list leave out the property's own filter instead,
  to show what another value would give. The Overview
  counts again as you pan, zoom, filter or show a layer, from the same facet index as the
  counts beside the layers, so a large layer costs no more than a small one. **GeoJSON** and
  **CSV** under it download the listed features (up to 50,000), each with its layer; the CSV
  has a column per property and the geometry as WKT. The `id` in the CSV is the feature's IRI
  (`https://example.org/rail#S01`), to paste into a query or join with another export; in the
  GeoJSON it is the id of the OGC API (`https://example.org/rail%23S01`, or only the local part
  under `--base-iri`). A layer the server cannot answer is left
  out, and the note under the buttons names it and says why. It stays open or closed as you left it,
  and on a phone it opens as a sheet over the bottom of the screen.
- **Colour by** draws a layer in a colour per value of a facet, with a key. The key, the filters
  and the Overview show a true/false property as **yes** and **no**; the downloads keep `true`
  and `false`. A facet's
  `tts:colorBy` (a number, lowest first) puts it at the top of that list.
- **Click** a feature to open its describe page beside the map. The page's small map uses the
  base map you picked (none fetches no tiles from elsewhere) and draws the feature in its
  layer's colour. On a phone the page opens over the lower part of the map. **Escape** closes it.
- **Search** finds features by the words of their names.
- **Labels** are in your browser's language when the data has one in it, else in English,
  else without a language. A pack can take text out of every label the map shows with
  `tts:labelStrip`, a regular expression: the RINF Atlas import below takes out RINF's
  validity period, so "Brussel-West (from 2022-12-11 until 2078-12-31)" shows as
  "Brussel-West".
- **Views**, when the shapes name some, show one theme at a time: see
  [Name views of the map](#name-views-of-the-map).
- **Fresh tiles**: the browser keeps the tiles it has seen, so panning back costs no request.
  After a write to the dataset, the page moves to the new data by itself within 30 seconds
  (at once when you change a filter, or come back to the tab), with no reload.
- **Refresh**, the round arrows among the map's buttons, loads the tiles, the counts, the
  Overview and the feature open beside the map again, and leaves the view and the filters as
  they are. The line at the bottom left says when the data is from ("Data as of 21:35:10"), or
  that a refresh failed. For data that changes all the time, such as the positions of vehicles,
  the clock under the button does the same **every 5 seconds**, **every 30 seconds** or **every
  minute**. It is off at first, rests while the page is hidden, and asks only whether anything
  changed until something did. The interval is in the page's link (`refresh=5`), so a screen on
  the wall can open the map with it.
- **Layers**: the eye beside a layer shows or hides it (**Show all** and **Hide all** do every
  layer). A layer drawn only from a closer zoom is greyed out until then, with a magnifier
  that zooms in to it. The funnel opens the layer's filters and shows how many are on.
- **Zoom to all the data**, under the zoom buttons, fits the map to every layer; the button
  under it picks the **base map**: OpenStreetMap, the same in grey (so coloured features stand
  out), none, and any the server adds. The last button goes fullscreen, with the layer list.
- **Tools**, the ruler under the base map button, draws an area that every layer is filtered
  by, measures lengths and areas, and shows the coordinates under the pointer: see
  [Draw an area, measure and read coordinates](#draw-an-area-measure-and-read-coordinates).
- **OGC API**, beside the dataset picker, explains how to open the map in a GIS: the dataset's
  OGC API address with a copy button, the address of each layer in view, the steps in QGIS, and
  whether you may edit each layer from there (see
  [Edit a layer in QGIS](#edit-a-layer-in-qgis)). The addresses come from the server, so they
  are right behind a reverse proxy with `--base-path` too.
- **Right-click** the map (a long press on a touch screen) for a menu about that place: copy
  its coordinates (latitude, longitude), as WKT, or in the EPSG code the Tools panel shows;
  **What's here?** lists the features under it, each opening its describe page; **Measure from
  here** starts a length there; **Show only what lies near here** filters every layer to what
  lies within the Tools panel's distance of it; centre or zoom in there; or open the place in
  OpenStreetMap. Esc or a click elsewhere closes it, and Shift+right-click gives the browser's
  own menu.
- The feature open beside the map is outlined in navy.
- The page's link keeps the view, the filters, hidden layers, the base map, the area, the
  refresh interval and the feature open beside the map (`feature=IRI`), so it can be shared: **Share** in the top bar
  copies it.

The map fetches its background from OpenStreetMap, which then learns where viewers look. For
private data, or heavy use, start the server with `--map-tiles` naming your own tile server,
or `--map-tiles none`. `--map-basemap` adds base maps to the menu, each as a title, an XYZ tile
URL and its credit, and, when the provider's tiles stop before zoom 19, the last zoom it has
(here 17). Past that zoom the map enlarges the tiles of zoom 17 instead of showing blank ones:

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl \
  --map-basemap 'Aerial|https://tiles.example.org/aerial/{z}/{x}/{y}.jpg|© Example Aerial|17'
```

The map's style lists the base maps the menu offers, and the page adds the grey one and none:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/tiles/style.json | grep -o '"title":"[^"]*"' | sed -n 1,2p
```

<!-- test: output -->
```text
"title":"OpenStreetMap"
"title":"Aerial"
```

Each comes with the last zoom of its tiles:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/tiles/style.json | grep -o '"maxzoom":1[0-9],"tiles"' | sed -n 1,2p
```

<!-- test: output -->
```text
"maxzoom":19,"tiles"
"maxzoom":17,"tiles"
```

On a large dataset the map's first request waits for TripleTrail to read the data's classes
and count every layer's facets: on all of RINF's countries, close to a minute. So once the
datasets are open, the server makes each one's map in the background, and its log says when
it is ready. It also builds the index of the search box. The counts of the panel without
filters stay until the next write, and so do those of each named graph (a panel that
shows one country's railway at a time asks for `graph=`), which it counts next, when the
dataset has at most 32 of them. It gives
each dataset at most five minutes (and each query the dataset's
timeout), and the named graphs five more; what is left then waits for the first visitor.
What it keeps in memory to draw each layer's tiles (its facet index) is the exception: one it had no
time for is made right after, in the background, one layer at a time, and the log line names
those layers (`out of time for the facet index of tunnel, which is made in the background`).
Until a layer's is made, its tiles are read with a query each, which can take seconds on a
large dataset, so the layers shown when zoomed out (a `tts:minZoom` of 5 or less, or none) get
theirs first, for at most a minute, before any facet is counted, and the log says when
(`ds: map tiles up to zoom 5 drawn from facet indexes`).
A layer whose geometries are not all in longitude and latitude (CRS84) gets no boxes in its
index, so its tiles and box filters take a query each, and the log names it (`no boxes in the
facet index of …`).
These indexes hold each feature of a layer, with its geometry, so on a large
dataset they take memory: they hold at most a quarter of `--memory-limit` or of a dataset's
`maxMemory`, or with neither a quarter of the machine's memory, and a layer whose index would
not fit is read with queries (the log says
`The facet index of building needs more than … MB`). Before the map it sorts the
dataset's IRIs and strings once, for queries with `MIN`, `MAX` or `ORDER BY` on them (the
log line `ds: string ranks of N terms`), and builds the range index of each property whose
values are numbers, dates or date-times (with up to a million distinct values), so that the
first `FILTER(?v > 10)` or date range after a start does not wait for it (the log line
`ds: range indexes: N built in S s`; with `--memory-limit` or a memory quota they take at
most an eighth of it, and the line says how many were left to the first query). A load, an update or new shapes make the counts
out of date, so the server makes the map again once the dataset has kept still for half a
minute after one, and logs `ds: after a change, map ready: …`; a load of many batches is
made again once, after its last batch. The map tiles away from what a write changed are kept
for the new data as soon as the server knows what changed, at the start of that work, so
panning elsewhere stays quick; the log line says how many (`keeping N map tiles away from
what the writes changed`). Until then a tile is drawn from what the server kept of the data
before the write, so a small write shows in the tiles a few seconds late (a large one or a
schema change, once the map is made again) while the map stays quick. A visitor who comes before that gets the counts from
before the write at once, marked `"stale": true`, the unfiltered ones and those of a box
alike, and the server starts making the map again right away; the panel then shows the new
counts on its next request. Under other filters, the features they keep are found on the new
data, and the facets those filters do not narrow are counted in what the server kept from
before the write, marked stale in the same way; so is the list of features under the map
(`/ds/tiles/features`), whose markers keep their places from before the write while the
features added since are read anew. A box's counts come back first: the server brings what it keeps
of each feature up to date for the features the write could have changed only, so after a
small write to one graph a new box is counted on the new data within seconds. Once that
warm-up is over, the counts from before the write are answered no more, even for a
collection it ran out of time for: those are counted on the new data while the visitor
waits. `--no-warm-up` leaves it all to the first visitor:

<!-- test: run -->
```sh
tripletrail serve --load network.ttl --bind 127.0.0.1:7879 2> serve.log &
for i in $(seq 100); do grep -q 'map ready' serve.log && break; sleep 0.1; done
kill $!
grep -o 'ds: range indexes: [0-9]* built' serve.log
grep -o 'ds: map ready: [0-9]* collections' serve.log
```

<!-- test: output -->
```text
ds: range indexes: 2 built
ds: map ready: 2 collections
```

## Describe pages

Every resource has a page at `/ds/describe?iri=…`. Open
<http://localhost:7878/ds/describe?iri=https://example.org/rail%23LV> for Leuven.

- **The header** names the resource's classes, its label and its IRI, with buttons: **Copy
  IRI**, **Share** (copies a link to the page and the tab you are on), **Open in map** (the
  dataset's map at the resource, with it selected; only for a resource with a geometry),
  **Explore** (walk the graph from it, see [The Explore page](#the-explore-page)) and
  **Export** (the description as Turtle, JSON-LD, N-Triples or RDF/XML, saved under the
  resource's name, such as `BXS.ttl`; signed in to the tools app, asked for with your key).
- **Overview** has the map of its geometries and its properties, grouped as the dataset's
  shapes say ([Make it yours: shapes](#make-it-yours-shapes)). Shapes can add tabs of their own.
  An `rdf:List` value, such as a shape's `sh:in ( "a" "b" "c" )`, shows as its members in
  order, with links to those that are resources; `()` shows as an empty list.
- **All properties** lists every triple of the resource, **Incoming links** every link to it.
  A linked resource shows its label, else the last part of its IRI (`S01`): hover it for the
  whole IRI.
- **Graph** draws its neighbourhood: what links to it on the left, its classes, links and
  values on the right. Click a node to open its page.
- **Data model** draws its classes and their superclasses as UML class boxes, from the
  shapes: their attributes with type and multiplicity (a filled dot when this resource has
  it), the classes they point at and the classes that point at them. Below it, every attribute
  as a table, and the model as a Mermaid class diagram to copy.
- **RDF** shows the description as Turtle, or JSON-LD, N-Triples or RDF/XML at a click, to read,
  copy or download.

The tab is in the address (`&tab=graph`), so a link opens the same view. Without a web UI
(`--ui none`), or without script, the page shows the same sections one under the other.

The page lists its tabs for a program too:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/describe -H 'Accept: text/html' \
  --data-urlencode 'iri=https://example.org/rail#LV' | grep -o 'data-label="[^"]*"'
```

<!-- test: output -->
```text
data-label="Overview"
data-label="All properties"
data-label="Incoming links"
data-label="Graph"
data-label="Data model"
data-label="RDF"
```

The same URL gives RDF to a program that asks for it:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/describe -H 'Accept: application/n-triples' \
  --data-urlencode 'iri=https://example.org/rail#LV'
```

<!-- test: output unordered -->
```text
<https://example.org/rail#LV> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <https://example.org/rail#Station> .
<https://example.org/rail#LV> <http://www.w3.org/2000/01/rdf-schema#label> "Leuven" .
<https://example.org/rail#LV> <https://example.org/rail#code> "LV" .
<https://example.org/rail#LV> <http://www.opengis.net/ont/geosparql#hasGeometry> _:b0 .
_:b0 <http://www.opengis.net/ont/geosparql#asWKT> "POINT(4.7158 50.8813)"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .
```

Blank nodes are named `b0`, `b1`… in the order they come, so the same description is the same
text. Turtle declares prefixes for the namespaces it uses (`rail:LV a rail:Station`). With
`--base-iri ds=https://data.example.org/`, IRIs under that prefix are served at their own URLs
as Linked Data: see [Linked Data](../server.md#linked-data).

To find a resource by name, type it in the search box of the web UI's top bar (or press `/`;
in a small window or on a phone, click the magnifier),
and pick a result to open its describe page. The same search answers programs, with the last
word as a prefix so that it works while typing:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/search/labels?q=leu' | grep -o '"iri":"[^"]*"'
```

<!-- test: output -->
```text
"iri":"https://example.org/rail#LV"
```

## The Search page

<http://localhost:7878/$/ui/search/ds> finds resources without SPARQL. It searches the dataset
picked in the top bar's search box and opens on the dataset's first class, with its results
already shown. The first class is one you wrote a shape for (in the dataset's shapes or its
pack) that has resources, else the largest; the classes of an ontology loaded next to the data
(`owl:Class`, `owl:AllDisjointClasses`, SKOS's and RDFS's own) come last. A link that names a
class opens that one.

- **Class tabs** at the top hold the classes with how many resources each has, in that order;
  the fifth and later are under **More (n)**. The arrow keys move between the tabs.
- The **search box** ("Search Section by name") keeps the resources whose label holds the
  words you type.
- The results follow every change, and the count reads "3 of 10 Station". Each result links
  to its describe page, and its **Open in** column to **Map** and **Explore**.
- **Chips** above the results show what narrows them: the text, each condition and a map
  area. × on a chip removes it, and **Clear all** removes them all.

The **filter panel** left of the results has a facet for each property of the class:

- A property with text, links to other resources, or yes and no lists its values, each with how
  many results it would leave given the other filters. Ticking values keeps the results with any
  of them, and **no value** keeps those without one. A link's facet has a box to find a value by
  name, and **Show more** lists more values.
- A number, a year, a duration (`PT1H30M`) or a time of day (`07:30`) has a from and to pair, both
  ends included. A date has a from and until pair that takes in both days, so the same day in both
  finds that day. When the property holds times as well, each day has a box for a time beside
  it; leave it empty for the whole day. Times are compared by when they are, also when they are
  written with different UTC offsets. Above the pair of a number or a year, a small bar chart shows how its values spread among the results the
  other filters leave: click a bar, or drag over several, to set the range to them (an end at
  the lowest or highest value leaves that side open). The bars of the chosen range are
  highlighted. `22,5` is read as 22.5. Text that is no number is flagged at its box, and the results stay.
- **Where**, the first facet of a class with geometries, keeps the results by where they are:
  see [below](#searching-by-place).
- **Geometry**, for the same classes, keeps the results by what they are on the map:
  see [below](#searching-by-geometry).
- **Filter properties** finds a facet by its name. The first four facets are open; the others
  open with a click, and only then ask the server for their values.
- On a narrow screen the panel folds into a **Filters (n)** button above the results.

#### Searching by place

Open **Where** and choose how to give the area under **By**:

- **A place by its name**: type a name under **Place**, as told below.
- **Near a point**: type a longitude, a latitude and a distance in metres, and press Enter or
  **Use this point**. The chip reads "within 5 km of 50.8355° N, 4.3357° E".
- **A pasted geometry**: paste WKT, or GeoJSON (a geometry, a Feature or a FeatureCollection),
  and click **Use this geometry**. WKT is in longitude and latitude unless it names its CRS
  first, as a `geo:wktLiteral` does. When it cannot be read, the page says what is wrong and
  where, and your text stays to be corrected.

A place's name lists the resources of any class that have a
geometry you may read. Pick one with a click, or with the arrow keys and Enter; a resource
without a name can be given by its IRI. **A result** says how the results lie to it: they meet
it (the default), are inside it, within a distance of it in metres, contain it, touch its edge,
cross it, partly overlap it, or are outside it (a pasted geometry takes the same relations). The count, the other facets, the table, the
cards and the map follow, and the chip reads as a sentence, such as "within 20 km of Mechelen".
**Search anywhere**, or × on the chip, takes the place away.

**Near another class**, lower in the same facet, keeps the results that lie near something else in
the data, such as the signals near a level crossing. Pick the **Class**, which lists the classes
with geometries and offers the search's own as "Another …", and type how many **Metres away** it
may be. Below it are the facets of that other class: they narrow what the results must be near,
their numbers count that class, and a line tells how many of it are left. The chip reads "within
50 m of a level crossing whose status is open", and × on it takes the filter away. With a place
as well, results must be near the one and lie as asked to the other; the other class's own
resources may be outside the place. The page's link, a saved search and the SPARQL keep all of
it. The Map page has no such filter, so **Open on the Map page** says that it shows more.

The place is found with the search by name, where `geometry=true` keeps the resources that have
a geometry:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/search/labels?q=mech&geometry=true' | grep -o '"label":"[^"]*"'
```

<!-- test: output -->
```text
"label":"Mechelen"
```

The **Near a point** search above is this one, for programs:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results --data-urlencode 'm={
  "class": "Station",
  "area": {"geometry": "POINT(4.3357 50.8355)", "rel": "dwithin", "dist": 5000}}' \
  | grep -o '"label":"[^"]*"'
```

<!-- test: output -->
```text
"label":"Brussels-Central"
"label":"Brussels-North"
"label":"Brussels-South"
```

A long geometry makes a long link: the page keeps such a search behind the `#` of its address,
which opens as before and is not sent to the server as part of it.

In the results' **Map** view the area can come from the map itself:

- The **tools** button on the map opens the Map page's drawing tools: a rectangle, a polygon, a
  circle or a corridor along a line. Click the tool, then the map; the tool that is on is
  highlighted, and Esc stops it. The drawing becomes the area in **Where**, where its relation
  and distance can be changed; drawing again replaces it, and **Clear area** takes it away.
- **Search in this view** takes what the map shows as the area, also across the antimeridian.
- **Search as I move the map**, off at first, does that each time the map comes to rest. Taking
  the area away, or giving another, turns it off.

Drawing needs a pointer; a place, a point and a pasted geometry give the same areas by keyboard.

When the place of a link was deleted, or you may not read it, the page says so and offers to
search anywhere.

#### Searching by geometry

Open **Geometry** to see the types of geometry the class has, each with how many results it would
leave. The first line, **no geometry**, finds the resources that no map shows: tick it to list
them and repair the data. A resource with two geometries counts under the type of each.

A class with lines also has **Length (m)**, and one with polygons **Area (m²)**, each with a bar
chart and a from and to pair like any number. They are measured on the ellipsoid, in metres and
square metres, whatever the coordinate system of the data.

On a class with a million resources these counts take some seconds. When one takes longer than
the server allows, the facet says that it was left out; **no geometry** still works.

The sections longer than 40 km, for programs:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results --data-urlencode 'm={
  "class": "Section",
  "where": [{"key": "@length", "op": "gt", "value": 40000}]}' \
  | grep -o '"iri":"[^"]*"'
```

<!-- test: output -->
```text
"iri":"https://example.org/rail#S07"
"iri":"https://example.org/rail#S08"
"iri":"https://example.org/rail#S11"
"iri":"https://example.org/rail#S12"
```

#### Other conditions

**Other conditions**, at the bottom of the panel, holds the conditions no facet shows, such as
"line contains 2" or "from is Brussels-South *or* maxSpeed = 300". **+ Condition** adds one:
each property offers the operators that fit it (comparisons and ranges for numbers, years and dates,
contains and starts with for text, yes or no for booleans, and a list to pick from for links to
other resources), and a value box suggests the values the property takes.

#### The results

Above the results, **Table**, **Cards** and **Map** switch how they show:

- **Columns (n)** picks the properties shown beside each result, each with all its values, such
  as every station a line runs through.
- In the table, click a column's header to sort by it, and again for the other way. The name and
  the properties with one value per result sort; the arrow shows which.
- **Sort** offers the same for the cards and the map's list. Once a place is chosen under
  **Where**, it also offers **Nearest first**: each result then shows its **Distance** to the
  place, 0 m for one that is in it. When the place goes, the sort before it comes back.
- **Cards** show each result's name, its class and the shown properties, for a few results with
  long values.
- **Map**, for a class the Map page has a layer of, lists the results beside a map of them
  (also a class drawn with a linked feature's geometry, such as masts drawn with the section
  they stand on; the link itself, `onSection`, is a facet and a column like any other): pointing at one
  in the list lights it up on the map, and the other way round, and a click on the map opens its
  describe page. **Open on the Map page** opens the class's layer alone there with the filters
  that page can say (ticked values, number ranges, words in a text, the map area); what it
  cannot say, such as the name search, is named beside the link: "The Map page can't filter by
  this, so it shows more: the name search "S0"". When the map draws the features under narrower
  classes only (each road is also a motorway or a local road), it opens the layers of those classes
  and says so. In the table, **Open in** has
  a **Map** link that opens each result on the Map page.
- The results come 50 at a time, "1–50 of 120", and **Show 50 more** adds the next ones below.
  The search pages up to its millionth result; narrow it to see past that.

- **Search this area**, in a layer's **Filter** panel on the Map page, opens the Search page
  on that class in the area the map is filtered by (drawn, or a feature's geometry) with its
  relation and distance, else within what the map shows. The area shows as a chip and in the
  **Where** facet, and the chip's × searches everywhere again. **Open on the Map page**
  takes it back. An area of another layer's features stays on the Map page.
- **Save search** keeps the search under a name, in your browser, for the dataset: the class,
  text, conditions, area, columns, sort and view. **Saved (n)**, beside the class tabs, lists them:
  click one to open it again, or **Rename** or **Remove** it. They stay in this browser only;
  to give a search to someone else, send its link.
- **Copy link** gives a link that opens the same search, the class, text, conditions,
  columns, sort and view included.
- **Download ▾ CSV** downloads the matching results with the shown columns, up to 10,000 rows
  (the `f=csv` answer below). When more match, the page says how many of them the file has.
- **SPARQL ▾** shows the SPARQL of the search, with a button to copy it, and **Open in Query**
  puts it in a new tab of the Query page, to refine it there.

Programs can run the same search. It is JSON in the `m` parameter: the class, the conditions
(`where`), extra columns (`show`) and the search box's text (`q`). This finds the fast sections leaving Brussels-South:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results --data-urlencode 'm={
  "class": "Section",
  "where": [{"key": "maxSpeed", "op": "gt", "value": 120},
            {"key": "from", "op": "is", "value": "https://example.org/rail#BXS"}],
  "show": ["lengthKm"]}' | grep -o '"iri":"[^"]*#S[0-9]*"'
```

<!-- test: output -->
```text
"iri":"https://example.org/rail#S08"
"iri":"https://example.org/rail#S09"
```

The page's link holds the same JSON. Ticking two values of a facet makes an `any` group, and a
number range is `between`. These are the sections leaving Brussels-South or Mechelen at 100 to
200 km/h:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results --data-urlencode 'm={
  "class": "Section",
  "where": [{"any": [{"key": "from", "op": "is", "value": "https://example.org/rail#BXS"},
                     {"key": "from", "op": "is", "value": "https://example.org/rail#MEC"}]},
            {"key": "maxSpeed", "op": "between", "value": "100..200"}]}' | grep -o '"iri":"[^"]*#S[0-9]*"'
```

<!-- test: output -->
```text
"iri":"https://example.org/rail#S04"
"iri":"https://example.org/rail#S06"
"iri":"https://example.org/rail#S08"
"iri":"https://example.org/rail#S09"
```

An `area`, west, south, east and north in longitude and latitude, keeps the resources whose
geometry meets it. These are the stations in central Brussels:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results \
  --data-urlencode 'm={"class": "Station", "area": [4.30, 50.82, 4.40, 50.87]}' | grep -o '"label":"[^"]*"'
```

<!-- test: output -->
```text
"label":"Brussels-Central"
"label":"Brussels-North"
"label":"Brussels-South"
```

An area can also be any geometry, as WKT or as the IRI of a resource that has one, with a
relation to it: `intersects`, `within`, `contains`, `touches`, `crosses`, `overlaps`, `disjoint`
or `dwithin` (within `dist` metres), as on the map. These are the stations at most 20 km from
Mechelen, itself included:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results --data-urlencode 'm={
  "class": "Station",
  "area": {"geometry": "https://example.org/rail#MEC", "rel": "dwithin", "dist": 20000}}' \
  | grep -o '"label":"[^"]*"'
```

<!-- test: output -->
```text
"label":"Brussels-North"
"label":"Mechelen"
```

The **Near another class** filter above is `near`, which keeps the resources that lie within a
distance of those of another class, or of others of the same class. It takes that class, a
distance in metres and, in its own `where`, the conditions the others meet. These are the stations with another station named after Brussels
at most 3 km away:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results --data-urlencode 'm={
  "class": "Station",
  "near": {"class": "Station", "dist": 3000,
           "where": [{"key": "label", "op": "starts", "value": "Brussels"}]}}' \
  | grep -o '"label":"[^"]*"'
```

<!-- test: output -->
```text
"label":"Brussels-Central"
"label":"Brussels-North"
"label":"Brussels-South"
```

With an `area` or a `near`, the results can come nearest first: `sort` by the `distance` to the
`area`, or to the nearest resource of `near`. Each row then has its `distance` in metres. These
are the stations by their distance from Mechelen, up to 30 km:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results --data-urlencode 'm={
  "class": "Station",
  "area": {"geometry": "https://example.org/rail#MEC", "rel": "dwithin", "dist": 30000},
  "sort": {"distance": "area"}}' \
  | grep -o '"distance":[0-9]*\|"label":"[^"]*"'
```

<!-- test: output -->
```text
"distance":0
"label":"Mechelen"
"distance":19503
"label":"Brussels-North"
"distance":21086
"label":"Brussels-Central"
"distance":22323
"label":"Leuven"
"distance":22611
"label":"Antwerp-Central"
"distance":22755
"label":"Brussels-South"
```

A long polygon does not fit in an address: send the same parameters as a form instead, with
`--data-urlencode` and no `-G`.

The facets' values and the suggestions come from `/ds/search/values`. `at` names the condition
to leave out, the facet's own, so each count is what that value alone would give with the other
filters. Here a facet of the stations sections leave from, with Brussels-South ticked and the
speed between 100 and 200:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/values --data-urlencode 'm={"class": "Section", "where": [
  {"key": "from", "op": "is", "value": "https://example.org/rail#BXS"},
  {"key": "maxSpeed", "op": "between", "value": "100..200"}]}' \
  --data-urlencode key=from --data-urlencode at=0 | grep -o '"count":[0-9]*,[^}]*"label":"[^"]*"'
```

<!-- test: output -->
```text
"count":2,"iri":true,"label":"Brussels-North"
"count":2,"iri":true,"label":"Brussels-South"
"count":2,"iri":true,"label":"Mechelen"
"count":1,"iri":true,"label":"Ghent-Sint-Pieters"
"count":1,"iri":true,"label":"Namur"
"count":1,"iri":true,"label":"Ottignies"
```

`q` narrows the values to those whose name holds a text: here the stations sections leave from,
among those whose name holds "brus", most used first:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/values --data-urlencode 'm={"class": "Section"}' \
  --data-urlencode key=from --data-urlencode q=brus | grep -o '"count":[0-9]*,[^}]*"label":"[^"]*"'
```

<!-- test: output -->
```text
"count":3,"iri":true,"label":"Brussels-South"
"count":2,"iri":true,"label":"Brussels-North"
"count":1,"iri":true,"label":"Brussels-Central"
```

With `buckets`, a number's values come in that many equal-width bars (at most 50) instead,
as the facet's chart draws them: the lowest and highest value, how many results have one, and
each bar's ends and count. Here the sections' speeds in five bars:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/values --data-urlencode 'm={"class": "Section"}' \
  --data-urlencode key=maxSpeed --data-urlencode buckets=5 | grep -o '"count":[0-9]*'
```

<!-- test: output -->
```text
"count":2
"count":3
"count":6
"count":0
"count":1
```

`/ds/search/classes` lists the classes and their properties with the kind of each, and
`/ds/search/sparql` gives the SPARQL of a search. See [search](../server.md#search-by-name).
On a large dataset, right after a write the list (and the Explore page's classes) may be the
one from before it for a moment, while the new one is made in the background: a class the
write added shows on the next visit.

### Search by meaning

When the dataset has embeddings (`tt:vector` values, see [vectors](03-data.md)), the Search
page's search box has a **Words · Meaning** switch. **Meaning** finds the resources whose
vector is nearest what you type, or nearest a resource whose IRI you paste, and lists the twenty
nearest with how similar each is, each linking to its describe page and to **Explore**. It
searches when you press Enter, not as you type. Meaning searches the whole dataset, of any
class, so the filters step aside (greyed out) until you pick **Words** again; the link keeps
the mode. The **⚙** next to the switch picks the property holding the vectors, the AI service
and its embedding model.

A text has to become a vector first, with the same embedding model that made the dataset's
vectors. Your browser does that, with the AI service you set up for the Workbench's AI tab
(**Key and model…**): it sends the text to that service's `/embeddings`, with your key, and
gives TripleTrail only the numbers it gets back. The key never reaches the server. Name the
embedding model under **⚙** (`text-embedding-3-small` for OpenAI, `mistral-embed` for
Mistral, `nomic-embed-text` for Ollama are filled in); the browser remembers it per service.
Anthropic has no embeddings, so pick another service for this. An IRI needs no AI service:
the resource's own vector is used.

Meaning asks [`/{dataset}/search/similar`](../vector-search.md#retrieval-for-graphrag), as
an application would. It finds the properties that hold vectors in the dataset's own search,
so the tools app at `/~/` searches by meaning too:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/search/vectors
```

<!-- test: output -->
```text
{"properties":[]}
```

The sample network has no embeddings, so the list is empty and the switch stays hidden.

## The Records page

<http://localhost:7878/$/ui/records/ds> browses the dataset's records like a database tool
lists its tables. On the left is a narrow rail of the classes with how many records each has;
**⟨** collapses it to icons (the browser keeps that) and **⟩** shows the names again. On a wide
window the dataset is the one picked in the top bar's search box, and on a narrower one the
rail has its own picker. It opens on the same class as the Search page: one with a shape of
your own and records, else the largest, never a class of the ontology itself such as
`owl:Class`. A record is a resource with an IRI: a blank node has no address to open, so it is
neither listed nor counted, and a class whose members are all blank nodes (an
`owl:AllDisjointClasses` axiom, say) shows *0 records* and says so. Pick a class, and the rest
of the page shows its records in a grid, a column per property:

Above the grid are the class's name and count, **Edit cells**, the **⋯** menu and **+ New**
(for a class that can be written). Under them is the filter bar:

- The search box keeps the records whose name holds the text (their IRI, for a record without
  one), case aside. It searches as you stop typing; Enter searches at once.
- **+ Filter** adds a filter as a chip: pick a property, an operator and a value. Every
  property of the class is in the list, not only the grid's columns, each named as the grid heads
  it: the name first (as the name column, *Station*), then the columns, then *Geometry* and nested
  objects. A number takes `=`, `≠`, `>`, `≥`, `<`, `≤` or
  *between* (`20..60`), a yes-or-no property *is yes* or *is no*, a date *on*, *from* or
  *until* (that day included), *before* or *after* (that day not included), as `2026-12-21` or with
  a time, `2026-12-21T06:00`, text *contains*, *is* (the exact text) or *starts with*, and a
  reference (*from*, *to*) *contains*, which looks in the linked resource's label and IRI. Every
  property, a geometry too, also takes *has a value* and *has no value*: `Geometry has no value`
  lists the stations still to be put on the map. Text is found case aside, except with *is*. A
  value that does not fit the property is refused with a note that says what fits:
  *maxSpeed takes a number, such as 120.* Each chip reads like
  `maxSpeed ≥ 120` and its **×** takes it off. While the search or a filter is on, the count
  says how many of the class's records are left (*6 of 12 records*).
- The **⋯** menu has **Download CSV** (the filtered records, up to 10,000, read with your token
  like the grid; each with every value of its columns, separated by `|`, also under a filter on
  that column), **Import CSV…** (for a class that can be written, see
  [below](#edit-a-record)), **Open as SPARQL** (the grid's query on the Query page), **Fit
  columns to the page**, **Fit to content**, **Pages instead of scrolling** (see below), and
  **Columns shown**, a box per column to hide or show it. Esc closes it.
- **Add a column…** in the **⋯** menu (for a class that can be written) adds a property to the
  class. A column *is* a property shape of the class's node shape, so this changes the
  dataset's shapes, exactly as **Add a property** on the [Shapes page](#the-shapes-page)'s
  Diagram does. Give the column a name (*Platforms*); the property's IRI is made from it in the
  class's namespace (`https://example.org/rail#platforms`) until you type one of your own. Pick
  its values: the Shapes page's kinds (Text, Whole number, Decimal number, Yes or no, Date, Date
  and time, Web address) or a link to another class, and whether a record has **One value per
  record** (`sh:maxCount 1`, on at first). **Add column** saves a new version of the dataset's
  own shapes, and the grid shows the new, empty column, ready for **Edit cells**. For a
  generated shape the own set gets a shape that refines it and holds only the new property, so
  the properties the data gives keep coming from the data. The Shapes page then shows the
  property on the same node shape, and its **History** lists the change, which a rollback
  undoes. A property the class has already is refused in the form; when the shapes cannot be
  changed here (they come from git, the dataset is read-only, or you may not change its
  shapes), the form says why.

The link keeps the search and the filters (`q=` and an `f=` per chip, such as
`f=maxSpeed+ge+120`), so a filtered grid can be shared or bookmarked.

- The values read as text. The first column, headed by the class's name, gives each record's
  name, or for a record without one the end of its IRI (`S03`), with the whole IRI as its
  tooltip. A link to another record is a small chip with that record's name, a yes-or-no
  value says *Yes* with a check or *No*, and a number stands right-aligned with its unit when
  the shapes give one (`rd:unit`, or `qudt:hasUnit` such as `unit:KiloM-PER-HR`, which shows
  as *km/h*). Columns are headed by the shape's `sh:name`. The CSV keeps the raw values.
- Click a column's header to sort by it.
- The grid loads more records as you scroll near its end, 100 at a time, and its foot says
  how many are loaded (*1–300 of 12,345*). A new sort, search or filter starts again from the
  top. It stops at 20,000 records and says so: narrow the search, or page instead. **Pages
  instead of scrolling** in the **⋯** menu pages through the records 50 at a time, with a box at
  the foot for 25, 100 or 500; the browser keeps both choices. The server does the sorting, the
  filtering and the paging, so a class of a million records stays quick.
- Each column starts as wide as its values, with empty space after the last one, so a record
  opened beside the grid leaves them in view. Right-click a column's header for **Fit columns
  to the page** and **Fit to content**, as in the **⋯** menu.
- A resource in a cell links to its describe page; a plain click on it opens the row's record, as a
  click on the row does. Ctrl+click it (⌘+click on a Mac) to describe it in the record drawer,
  and Ctrl+Shift+click to open the drawer at the resources that link to it, as the
  Query page's table does; Ctrl+click on a label does the same for the record. With the keys:
  Ctrl+Enter and Ctrl+Shift+Enter on a link, or, while editing cells, on the cell picked.
  A resource of another class opens as a record of its own class: a station from a section's
  **from** shows and edits as a station, and the address names its class with `of=Station`
  beside the grid's `class=Section`.

Click a record and it opens in a drawer that slides over the grid's right side; the grid keeps
its columns as they were, and the record's row is marked. At the drawer's top, **↑** and **↓**
step to the previous and next record of the grid as it is filtered and sorted, loading the
next records or turning the page when they need to, and say where you are (*3 of 11*); **×** or Esc closes the drawer and puts the focus back
on the row. Under them are the record's name, its class and its IRI with a button that copies
it, then **Edit** (for a class that can be written), **Map** (for a record with a geometry) and
**Open in**, with **Describe**, **Explore** and **Open as SPARQL**, which open the record in the
other tools. Three tabs follow:

- **Details** shows a small map of the record's geometry, with its WKT one click away under
  it, and the record as a form drawn from the shapes: their groups in their order, as headed
  sections, each property with its viewer (`dash:viewer`). A property shape of your own without
  `sh:group`, such as one that only adds `sh:maxInclusive`, leaves its property in the group it
  had; only `sh:group` moves it.
- **Linked from** lists the resources that link to the record, with how many on the tab.
- **Triples** lists the record's own triples, as **Open as SPARQL** would find them.

**Edit** opens the edit form in the same drawer, wider for the geometry's map. On a phone the
drawer covers the page. The link holds the class and the record (`?iri=`), so it can be shared
and opens the drawer. The form is made on the [Shapes page](#the-shapes-page) (its names,
order, groups and what each reader shows). A property
kept from the forms with `tts:hiddenFrom tts:Reader-Forms` (see
[below](#keep-a-property-from-the-record-forms)) does not show in the form.

The grid uses the search above with three more parts: `sort` (a key, or `{"key": …, "desc":
true}`; the label by default), `q` (the label contains it, case aside) and the `offset`
parameter. These are the longest sections after the first:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results --data-urlencode 'm={
  "class": "Section", "show": ["lengthKm"], "sort": {"key": "lengthKm", "desc": true}}' \
  --data-urlencode limit=3 --data-urlencode offset=1 | grep -o '"iri":"[^"]*#S[0-9]*"'
```

<!-- test: output -->
```text
"iri":"https://example.org/rail#S11"
"iri":"https://example.org/rail#S12"
"iri":"https://example.org/rail#S08"
```

A reference's *contains* filter adds a `contains` condition, which looks in the linked resource's
label and IRI:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results \
  --data-urlencode 'm={"class": "Section", "where": [{"key": "from", "op": "contains", "value": "south"}]}' \
  | grep -o '"count":[0-9]*'
```

<!-- test: output -->
```text
"count":3
```

`f=csv` gives the same rows as CSV, the IRI and the label first (with Windows line ends,
which `tr` takes out here):

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results \
  --data-urlencode 'm={"class": "Station", "q": "brussels"}' --data-urlencode f=csv | tr -d '\r'
```

<!-- test: output -->
```text
iri,label
https://example.org/rail#BXC,Brussels-Central
https://example.org/rail#BXN,Brussels-North
https://example.org/rail#BXS,Brussels-South
```

The form is the describe view read for the forms reader:
`/ds/describe?iri=…&format=view&reader=forms`.

### Edit a record

When you may write the dataset (on a server with tokens, see
[Access control](12-access-control.md)), the grid has **+ New** and a record has **Edit**. Both open the record as a form of
the keys you can write: a box per value, drawn by its editor (a checkbox for a boolean, a date
picker for a date, a number box for a number), a row per language for text with a language,
and **+ Add** for a key that takes several values. A date and time has its time zone beside it:
an existing value keeps the zone it has (`Z`, `+01:00` or none), a new one starts with your
browser's, and you can pick UTC or no zone. The form is headed by the record's name
(*Edit Brussels-Central*). A reference shows the record it holds by name, `S05` for a section
without a label, with its IRI when you hover the box. A reference to another record is found by
its name: type a few letters and pick it from the list. A name typed in full is taken when you
leave the box, if exactly one record has it (whatever its case); when several do, pick one.
A link to records of several classes, such as a work order's equipment, finds them by name in any
class. A key the dataset's own shapes require
(`sh:minCount`) is marked with `*`. The generated shapes require nothing: that every record has
a key now does not stop you from removing it (see [The REST API](#the-rest-api) below).

- Each change is checked by the server as you make it, against the record's shape. What breaks
  the shape (a required key left empty, a value out of range) shows under its field as a
  warning, and **Save** saves the record all the same: the shapes flag what is wrong, they do
  not stop you from saving a record you will finish later. Only what cannot be written at all,
  such as text in a number box, shows as an error, and then **Save** refuses.
- On a dataset that [refuses writes that break its
  shapes](06-validation-and-reasoning.md#refuse-writes-that-break-the-shapes), what the change
  would break shows as an error instead, before you save. **Save** and **Delete** then say that
  nothing was written and why, also when the reason is another record, such as a section that
  starts at the station you delete. Your values stay in the form. A grid's changes and a CSV
  file's rows are marked in the same way. What the record broke before stays a warning.
- A saved record that breaks the shapes says so where it is read, not only while it is edited:
  when you may write it, the record shows "This record breaks the shapes" above its values and
  the shape's message under each value concerned, for a record saved that way and for one loaded
  so. Without an `sh:message` in the shape, it is a sentence with the property's name, such as
  "Platforms is missing.", "Length must be 0 or more." or "Length: “long” is not a number." The
  SHACL constraint behind it is in the message's tooltip. The page runs the edit form's check with
  no change for it (`PATCH {}` with `?dry=true`); a record that breaks nothing shows nothing new.
- A column has the datatype that your shape gives it, also when some of its values are of
  another type: "large" in a column of numbers is shown as it is, in a text box, and the number
  you put in its place is saved as a number.
- On a dataset that keeps its RDFS or OWL entailment, a value that only follows from another key
  is shown without a box, with where it comes from: "Derived from title: change it there." Save
  a new title, and the label follows.
- **Save** sends only the keys you changed. If someone saved the record since you opened it, a
  dialog shows their values beside yours: **Keep mine** saves yours over theirs (the keys you
  did not change keep theirs), **Take theirs** opens the record as it is now.
- A new record takes the IRI you give it, else one from the shape's `tts:iriTemplate`, else a
  `urn:uuid:` IRI.
- On a dataset whose default graph is the union of its named graphs, **Stored in** names the graph
  that a new record goes to. At first that is the graph that holds all records of the class you
  see, so that colleagues who may read only that graph see the new one too. Otherwise it is the
  default graph, or the one graph you may add to. Pick another in the list, which has the graphs
  you may add to. A record that you change stays in its own graph, and a dataset without named
  graphs shows nothing about this.
- **Delete…** first says how many links from other resources would be left pointing at the
  record (the links you can see: those you may not read are not counted). A record of two classes,
  such as a room that is also a space, goes from both, with its geometry. When it has values that
  the form does not show, those stay, and the dialog says so before you delete.
  A nested object, such as an address without an IRI of its own, goes with the record; one that
  another record links to as well stays, and the dialog says that too.
- The geometry is a WKT box with a map under it. Type the WKT in WGS 84, longitude then
  latitude, and the map follows it; a WKT that cannot be read is named next to the box, and Save
  writes nothing until it can. On the map, **Point**, **Line** and **Polygon** draw a new part
  (click each vertex; click the first one again to close a polygon), **Edit** moves a vertex (drag
  it), adds one (drag the midpoint between two) or deletes one (right-click it), and **Clear**
  takes the geometry away. What you draw is written into the box. Several parts of one type are a
  MULTI geometry. The geometry keeps the CRS it is stored in: one in Belgian Lambert 72 is shown in
  WGS 84 and written back in Lambert 72.

  For a geometry stored in such a grid, a list above the box offers **EPSG:31370 (as stored)** next
  to **WGS 84**. As stored, the box shows the grid's own coordinates, and what you type there is
  written digit for digit, without a conversion; the map still shows the place. A WKT that starts
  with that CRS (`<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(147500 219010)`, or
  `SRID=31370;POINT(147500 219010)`) is taken whatever the list says; any other CRS is refused,
  and so are coordinates outside the area of the grid. What you draw on the map appears in the grid
  to the millimetre, and vertices you leave alone keep their digits. The page remembers your choice.
  A new record, and one without a geometry, has the same list when all the geometries of its class
  are stored in that one system. When they are in several, or the class has none yet, you give the
  geometry in WGS 84.
- **Import CSV…** in the grid's **⋯** menu creates or changes records of the class from a CSV file (`,` or
  `;` between cells, up to 1,000 rows), in three steps. Nothing is written before the last.
  - **File**: drop the file or choose it. The dialog says what it read (rows, columns, the
    separator, the size, and the encoding when it is not UTF-8 but Windows-1252, as Excel on Windows
    writes) and shows the first rows. **Download an empty CSV for …** gives a file
    with an `id` column and a column per key, to fill in.
  - **Columns**: each column of the file with its first values, the key it goes to, that key's
    type (with its unit, and whether it is required) and how it was matched. A link column says
    how its values name the records: **matched by the Station's** IRI, or a key of theirs such
    as `code` or `label` (codes are matched by code at first). A column named as
    a key or its title (case, spaces and signs aside: `Length km` finds `lengthKm`) goes to it at
    first; pick another key, the record's id, or *(leave out)*. **Rows find their record by**
    says whether the id column picks the record a row changes, or every row is new. Required keys
    and the geometry that the file does not have are named under the table. For a class whose
    geometry can be written, **Geometry** under the table says where it **comes from**: a
    latitude and a longitude (WGS 84 degrees), **X and Y in a coordinate system** (an EPSG code
    such as `EPSG:31370`, Belgian Lambert 72), or WKT (in WGS 84, or in the code you give, or in
    the cell's own `<…>`). X, or the longitude, comes first in both, in `EPSG:4326` too; only a
    cell's own `<…>` keeps the order of a GeoSPARQL literal, latitude first in `EPSG:4326`. Columns named `Lat`/`Lon`, `X`/`Y` or `WKT`/`Geometry` are picked at
    first; their rows in the table say *Makes the geometry*. A decimal comma is fine. A row
    whose geometry cells are empty keeps the record's geometry.
  - **Review** checks every row against the shapes by itself, and writes nothing. The rows show
    as they will be written: links by their labels, yes/no, numbers with their unit, and a changed
    value as old → new, where old is everything the record has there and the import replaces, and the geometry as the point's latitude and longitude. A cell that cannot
    be written is outlined, with the reason under the row ("maxSpeed: “fast” is not a whole
    number. It takes one such as 120.", "Geometry: Lat 95 is not between -90 and 90."). Columns of numbers with a decimal comma (`23,689`)
    are named above the rows. In a file with `;` between the cells they are read as numbers for a
    key of numbers, and the rows show them as they will be written (23.689). **Decimal sign of its
    numbers**, under the file in the first step, changes that; choose *comma* for a file with
    commas between the cells, where `"1,234"` may also be a thousand. When the dataset has
    named graphs, **New records are stored in** above the rows names the graph they go to, chosen
    as in the form of a new record. A row that breaks a
    shape is imported anyway and listed under Validation. **All**, **New**, **Changed**, **No
    change** (when there are any), **Needs a fix** and **Breaks a shape** keep those rows. Rows are written in one transaction, so a row
    that needs a fix holds back the others: **Skip the rows that need a fix** (on at first) leaves
    them out, or fix the file and choose it again (the columns you matched are kept). The button
    says what it does: **Import 4 records**.
  - When it is done, **Show them in the grid** keeps the grid to the records just imported (the
    *Imported just now* chip; × shows them all again. Unlike the other chips it is not kept in
    the page's link), and **Download the skipped rows** gives
    the skipped lines as a CSV, as they were in the file.

  A row whose `id` is a record already changes it, and its empty cells leave those keys as they
  are. So do cells that say what the record has: a file from **Download CSV**, corrected in a
  spreadsheet, changes only what you corrected. The review counts the rows that change nothing under
  *No change*, also when their geometry is where it was, and leaves them out of the import. Any other row is a new record. A key that takes several values takes them in one cell,
  separated by `|`, and a key of texts with a language takes a column per language, mapped as
  `label@nl`.
- A link with `field` opens a record's form at that field, marked and with the cursor in it:
  `/$/ui/records/ds?class=Section&iri=https%3A%2F%2Fexample.org%2Frail%23S07&field=maxSpeed`.
  The field is a key or its property's IRI, as a validation result names it, so a finding links
  straight to the value to fix. After the save, **Check it against its shapes again** says
  whether the record conforms now. Where you may not edit the record, the link shows it with
  that row marked.
- A key whose path is more than one property and an embedded object are shown but not edited
  here, and so is the geometry of a class whose geometry is not one property or two
  (`geo:hasGeometry/geo:asWKT`).

The page does it with the REST API's writes [below](#the-rest-api) (with `?dry=true` for the
checks), and the geometry with the OGC API's (`PATCH` of the record's feature,
[below](#ogc-api-features-data-for-gis-tools)). Which classes and keys you may write is in
`/ds/search/classes`: per class `writable`, `rest` (where its records are written),
`collection` (where its geometry is written) and `shape` (the node shape that **Add a column…**
adds to), per key `writable` and `required`:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/search/classes | grep -o '"rest":"[^"]*","shape":"[^"]*","title":"[^"]*","writable":true'
curl -s http://localhost:7878/ds/search/classes | grep -o '"collection":"[^"]*"'
```

<!-- test: output -->
```text
"rest":"Section","shape":"urn:tripletrail:shape:https%3A%2F%2Fexample.org%2Frail%23Section","title":"Section","writable":true
"rest":"Station","shape":"urn:tripletrail:shape:https%3A%2F%2Fexample.org%2Frail%23Station","title":"Station","writable":true
"collection":"Section"
"collection":"Station"
```

### Edit in the grid

To change a few values in many records, edit them in the grid. **Edit cells** (next to **+
New**, for a class you may write) turns the grid into a sheet:

- Click a cell, or move to it with the arrow keys, and press **Enter** to edit it; a
  double-click does the same. **Enter** keeps the value, **Esc** puts the old one back. A cell
  is edited with the form's editor for its key: a number box, a checkbox, a date picker, a
  reference found by its name (type a few letters, or the IRI), and a list of values one per
  line (**Shift+Enter** for the next line; a list of references shows their IRIs). Where your
  shapes list the values of the key with `sh:in`, you choose from that list. A number may
  have a decimal comma: `22,5` is read and shown as 22.5. Text that is no number, such as
  `1.234,5`, is refused with a message, here and in the form.
- A changed cell is marked with ✎ and a dashed outline, and its tooltip says what it was. The
  bar above the grid counts the changes ("3 changes in 3 records"), with **Save…** and
  **Discard**. The changes stay while you page, sort or filter.
- **Save…** first reads the records as they are now and shows each change in a table: the
  record, the field, its value now and after the save. A value someone changed since you read
  the grid is marked there. **Save** then writes all of them in one batch: all are saved, or
  none. If a record cannot be written (someone saved it after the preview, or a value cannot be
  written), nothing is: its row is marked with the server's words, and your changes wait in the
  bar to be fixed, saved again or discarded. A save that breaks the shapes is saved, and the bar
  says how many records break them.
- **Undo last save** writes back the values the last save replaced, again in one batch. It is
  refused when one of those records changed after the save.
- **Set value…** (in the bar) gives one key a value on every record the grid's filter keeps,
  also those on other pages: pick the key, type the value (empty removes it), and **Preview**
  says how many records it changes and shows the first five, now and after. **Add to the
  changes** puts them with the others in the bar, to save, discard or undo like the cells you
  edit.
- **Find and replace…** changes a text in one key of the filtered records. The text is found as
  typed, case and spaces included; with **Regular expression**, `$1` in the replacement takes the
  first group, and `(?i)` at the start ignores case. **Preview** counts the records it changes
  and shows five, before and after. One save writes at most 1,000 records, those with changes
  already included: narrow the filter when there are more. Both take keys with one value.
- A cell that does not show all the values of a record says so: *N100, N101, … +2 more*. Open the
  record to see them all.
- Geometries, embedded objects, text with a language, keys with ten values or more and cells with
  *+2 more* are edited in the record's form, not in the grid. **Done editing** goes back to opening a record
  with a click; it waits until the changes are saved or discarded.

The save is a [batch of the REST API](#the-rest-api): a `PATCH` per record with the keys you
changed, each with the ETag the preview read as its `ifMatch`, so that a record saved by
someone else in the meantime is refused (412) and nothing is written:

<!-- test: run -->
```sh
curl -s -X POST http://localhost:7878/ds/api/batch -H 'Content-Type: application/json' -d '{"operations": [
  {"method": "PATCH", "dataset": "Section", "id": "https://example.org/rail#S01", "record": {"maxSpeed": 60}},
  {"method": "PATCH", "dataset": "Section", "id": "https://example.org/rail#S02", "record": {"maxSpeed": 60},
   "ifMatch": "\"an-old-etag\""}]}' | grep -o '"status":[0-9]*'
```

<!-- test: output -->
```text
"status":424
"status":412
```

Find and replace counts its records with a search: `has` finds a text as typed (case and
all), `matches` a regular expression. Here, the sections whose line is only digits:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/search/results --data-urlencode 'm={"class": "Section",
  "where": [{"key": "line", "op": "matches", "value": "^[0-9]+$"}]}' | grep -o '"count":[0-9]*'
```

<!-- test: output -->
```text
"count":11
```

## The Explore page

<http://localhost:7878/$/ui/explore/ds> starts the Explore page without a resource. Type a name
in its box, such as `Brussels`, and the matches appear as you type, grouped by class; pick one
with the arrow keys and Enter (or a click) to start there. A pasted IRI starts there too. Under
the box, a chip for each class of the dataset gives its number of instances, the largest first,
named as the dataset's shapes name it (a filter box narrows a long list): click a chip and the
box lists that class's resources, and words typed then search that class only. A resource
without a label is listed by the last part of its IRI (`S07` for the sections of the sample
network), marked "no label", and typing that name finds it. Labels in several languages are shown
in your browser's, else in English. Backspace in the empty box goes back
to all classes.

<http://localhost:7878/$/ui/explore/ds?iri=https://example.org/rail%23BXC> draws the graph
around Brussels-Central: the station, the two sections that link to it and its geometry. The
geometry has no IRI of its own (it is a blank node), so its node is named by the link to it and
its WKT type, `hasGeometry · Point`; a blank node with a class shows the class instead, and
one with a label its label. A list (`rdf:List`) is one node named by its members,
`(a b c)`; selecting it lists them in order in the side panel, each resource a link to start
exploring there. A chain of list cells that loops or does not end stays a blank node.
Click a node to open its links. Click S01 and then Brussels-South, and the graph grows to the sections leaving
Brussels-South and the stations at their other ends. The new nodes appear around the one you
opened; the nodes already drawn stay where they are.

- A node with many links of one kind shows the first 8 and a box such as `has (9,950 more)`;
  click it for 50 more.
- The panel beside the graph shows the selected node's values and links, with **Collapse**,
  **Pin** (or drag the node), **Hide**, **Open page** for its describe page (in the tools app,
  the **Describe** tool in the same tab; in the admin UI, a new tab), and **Start here**.
- **Filter** hides links by predicate and nodes by class, and **Fit** brings everything into view.
- **View** sets how the graph is drawn, as the Query page's graph view does: edges straight or
  curved, edge labels as names, as short symbols (`a` for `rdf:type`, `⊂` for
  `rdfs:subClassOf`, `geo` for `geo:hasGeometry`…) or none, node labels on or off, and the
  node size. The browser keeps the choice; **Reset** goes back to straight edges with names.
- Ctrl+click a node (⌘+click on a Mac), or press Ctrl+Enter on it, to describe it in the panel
  without opening its links; a plain click or Enter opens them as well.
- Under the graph, **Classes on the canvas** gives each class drawn its colour and number of
  nodes. Click one to highlight its nodes (the others fade), and again to stop; **×** hides
  the class, and its chip, struck through, shows it again.
- The page's link holds what is open and hidden, so it can be shared. The Map page's detail
  panel and the Search page's results have an **Explore** link to it.

**CONSTRUCT** saves `explore.rq`, the query that gives the links shown, to use as a starting
point elsewhere. A blank node has no name to put in a query, so its links are a pattern of
their own, `?b1` standing for the blank nodes reached that way. For the start above it is:

<!-- test: file explore.rq -->
```sparql
# The links shown on the Explore page of ds, from https://example.org/rail#BXC
CONSTRUCT {
  ?s ?p ?o .
  <https://example.org/rail#BXC> <http://www.opengis.net/ont/geosparql#hasGeometry> ?b1 .
}
WHERE {
  {
    VALUES (?s ?p ?o) {
      (<https://example.org/rail#S02> <https://example.org/rail#from> <https://example.org/rail#BXC>)
      (<https://example.org/rail#S01> <https://example.org/rail#to> <https://example.org/rail#BXC>)
    }
    ?s ?p ?o
  }
  UNION
  {
    <https://example.org/rail#BXC> <http://www.opengis.net/ont/geosparql#hasGeometry> ?b1 .
    FILTER(isBlank(?b1))
  }
}
```

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/sparql -H 'Accept: application/n-triples' \
  -H 'Content-Type: application/sparql-query' --data-binary @explore.rq
```

It gives the three links, the geometry as a blank node whose name (after `_:`) differs from
run to run:

<!-- test: output contains -->
```text
<https://example.org/rail#S02> <https://example.org/rail#from> <https://example.org/rail#BXC> .
<https://example.org/rail#S01> <https://example.org/rail#to> <https://example.org/rail#BXC> .
<https://example.org/rail#BXC> <http://www.opengis.net/ont/geosparql#hasGeometry> _:
```

**To query** opens the links shown as a question to ask of the whole dataset, in a new tab
of the Query page (the tab you had stays as it was). Each node becomes a variable named after
its label, and each link a triple pattern with its predicate. Select a node and tick **Keep this
IRI in To query** to write that node as itself instead, or **Add its class in To query** to add
`?x a <Class>`. The button is off until a link is shown. For Brussels-Central with S01 and S02 opened, the geometries
hidden with **Filter**, and Brussels-Central kept, the new tab holds:

<!-- test: file pattern.rq -->
```sparql
# The links shown on the Explore page of ds, from https://example.org/rail#BXC, as a pattern:
# each node a variable, unless kept as its IRI.
SELECT DISTINCT ?S02 ?S01 ?Brussels_South ?Brussels_North WHERE {
  ?S02 <https://example.org/rail#from> <https://example.org/rail#BXC> .
  ?S01 <https://example.org/rail#to> <https://example.org/rail#BXC> .
  ?S01 <https://example.org/rail#from> ?Brussels_South .
  ?S02 <https://example.org/rail#to> ?Brussels_North .
}
LIMIT 100
```

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/sparql -H 'Accept: text/csv' \
  -H 'Content-Type: application/sparql-query' --data-binary @pattern.rq
```

Its answers are every pair of sections that meets at Brussels-Central the same way, the pair
drawn among them:

<!-- test: output contains -->
```text
https://example.org/rail#S02,https://example.org/rail#S01,https://example.org/rail#BXS,https://example.org/rail#BXN
```

**SVG** saves the picture.

**Map** shows a map beside the graph. Every node with a GeoSPARQL geometry is drawn on it:
here the stations as points and the sections as lines, in the colours of the graph. Selecting a
node selects it on the map, and clicking a feature on the map selects its node. The map
follows what the graph shows until you move it. The link keeps the map open.

To see how two resources are connected, select one and click **Path from here**. Then select
another node, or type an IRI and click **Find**. The page adds the shortest path between them,
up to 8 links followed in either direction, and draws it highlighted. The link keeps the path,
and **Clear paths** removes it. The page runs TripleTrail's path search
([chapter 5](05-routing.md)) over every link between IRIs except `rdf:type` and hidden links,
searching from both ends at once, so it stays quick on a large dataset.
From Brussels-North to Ottignies:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX rdf:  <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
PREFIX path: <http://w3id.org/tripletrail/path#>
SELECT ?step ?from ?edge ?to WHERE {
  SERVICE <http://w3id.org/tripletrail/path> {
    [] path:source ex:BXN ; path:target ex:OTN ; path:direction "both" ; path:maxLength 8 ;
       path:exceptPredicate rdf:type ;
       path:step ?step ; path:from ?from ; path:edge ?edge ; path:to ?to .
  }
} ORDER BY ?step
```

<!-- test: output -->
```text
step,from,edge,to
1,https://example.org/rail#BXN,https://example.org/rail#to,https://example.org/rail#S02
2,https://example.org/rail#S02,https://example.org/rail#from,https://example.org/rail#BXC
3,https://example.org/rail#BXC,https://example.org/rail#to,https://example.org/rail#S01
4,https://example.org/rail#S01,https://example.org/rail#from,https://example.org/rail#BXS
5,https://example.org/rail#BXS,https://example.org/rail#from,https://example.org/rail#S09
6,https://example.org/rail#S09,https://example.org/rail#to,https://example.org/rail#OTN
```

When you don't know the other end, select a node and click **Find nearest…**. The form asks
for a condition: a class, a link the node must have, words (full-text search) or a SPARQL
pattern over `?target`. It also asks how many nodes to find and how far to look (at most 8
links). **Find** lists the nearest matches with their distance and draws them with their paths,
highlighted; click a match to select it. The page uses the path search's `path:nearest`
([chapter 5](05-routing.md)), which stops as soon as it has them. **Open as SPARQL** opens the
query on the Query page, and the link keeps the search, so it finds the same list again. From
Antwerp-Central, the two nearest stations:

<!-- test: query -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX rdf:  <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
PREFIX path: <http://w3id.org/tripletrail/path#>
SELECT ?target ?length WHERE {
  { SELECT DISTINCT ?target WHERE { ?target a ex:Station } }
  SERVICE <http://w3id.org/tripletrail/path> {
    [] path:source ex:ANT ; path:target ?target ; path:nearest 2 ; path:minLength 1 ;
       path:maxLength 8 ; path:direction "both" ; path:exceptPredicate (rdf:type) ;
       path:length ?length .
  }
} ORDER BY ?length ?target
```

<!-- test: output -->
```text
target,length
https://example.org/rail#GNT,2
https://example.org/rail#MEC,2
```

## OGC API Features: data for GIS tools

`/ds/ogc` serves the dataset as [OGC API – Features](https://ogcapi.ogc.org/features/), which
QGIS, ArcGIS, Leaflet and OpenLayers read without SPARQL. In QGIS: *Layer → Add Layer → Add
WFS / OGC API – Features Layer*, a new connection with the URL `http://localhost:7878/ds/ogc`,
then pick a collection. The Map page's **OGC API** button shows the same steps with the
address to copy.

Each class with a geometry is a collection:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/ogc/collections?f=json' | grep -o '"id":"[A-Za-z]*"'
```

<!-- test: output unordered -->
```text
"id":"Section"
"id":"Station"
```

A class that your shapes describe is a collection even when the data has no feature of it yet;
a dataset can [leave those out](#shape-packs) of the list.

A collection's items are GeoJSON features, with the class's facets: the properties the map shows and
filters by, an IRI as its label in the reader's language (`lang=nl`, or the browser's
`Accept-Language`: the first of its languages that the resource has a label in). `bbox` keeps those in an area,
and `filter` takes a [CQL2](https://docs.ogc.org/is/21-065r2/21-065r2.html) expression over
the properties:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/ogc/collections/Station/items?bbox=4.2,50.75,4.8,51.05&f=json' \
  | grep -o '"label":"[^"]*"'
```

<!-- test: output unordered -->
```text
"label":"Brussels-Central"
"label":"Brussels-North"
"label":"Brussels-South"
"label":"Leuven"
"label":"Mechelen"
```

Each feature has one geometry: of the alternatives its shape's geometry path lists, the first
that gives it one (a track's own line before that of the section it is part of), with
longitudes and latitudes to 7 decimals, about a centimetre. `geometries=all` gives all of
them as a `GeometryCollection`.

A page says how many features match in all, so a client can show "1–2 of 5" before it pages
on. Its `next` link leads to the following page, and a client that follows them all, as
QGIS does to load a layer, gets each feature once; deep pages are as quick as the first,
since TripleTrail keeps each collection's order rather than skipping to the page:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/ogc/collections/Station/items?bbox=4.2,50.75,4.8,51.05&limit=2' \
  | grep -o '"number[A-Za-z]*":[0-9]*'
```

<!-- test: output -->
```text
"numberMatched":5
"numberReturned":2
```

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/ogc/collections/Section/items -d f=json \
  --data-urlencode 'filter=maxSpeed > 150 AND electrified = true' | grep -o '"line":"[^"]*"'
```

<!-- test: output unordered -->
```text
"line":"25"
"line":"25"
"line":"36"
"line":"2"
"line":"50A"
"line":"161"
"line":"161"
```

A facet whose values are IRIs shows each one as its label (in the reader's language, `lang=…`
or the browser's), and a filter takes either: with a `country` facet, `country=Belgium` keeps the
same features as `country=http://publications.europa.eu/resource/authority/country/BEL`, so a
value copied from a feature filters by it.

A section's `from` and `to` stations are no facets, so they are not among its properties.
`properties=*` gives every property, IRIs as IRIs, and `properties=line,to` just those:

<!-- test: run -->
```sh
for p in '' '*' 'line,to'; do
  curl -s -G http://localhost:7878/ds/ogc/collections/Section/items -d f=json -d limit=1 \
    ${p:+--data-urlencode "properties=$p"} | grep -o '"properties":{[^}]*}'
done
```

<!-- test: output -->
```text
"properties":{"electrified":true,"lengthKm":2,"line":"0","maxSpeed":50}
"properties":{"electrified":true,"from":"https://example.org/rail#BXS","lengthKm":2,"line":"0","maxSpeed":50,"to":"https://example.org/rail#BXC"}
"properties":{"line":"0","to":"https://example.org/rail#BXC"}
```

`IN` keeps the features with one of a list of values. A list of strings matches a value by its
text, whether the value is a plain string, a string with a language tag, or an IRI, so a list
of names works however the names were written:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/ds/ogc/collections/Station/items -d f=json \
  --data-urlencode "filter=label IN ('Leuven', 'Namur', 'Atlantis')" | grep -o '"label":"[^"]*"'
```

<!-- test: output unordered -->
```text
"label":"Leuven"
"label":"Namur"
```

GIS tools that read [JSON-FG](https://docs.ogc.org/is/21-045r1/21-045r1.html) (GeoJSON with
time and other CRSs) ask for it with `Accept: application/vnd.ogc.fg+json`, or add `f=jsonfg`:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/ogc/collections/Station/items?f=jsonfg&limit=1' \
  | grep -o '"conformsTo":[^]]*]'
```

<!-- test: output -->
```text
"conformsTo":["http://www.opengis.net/spec/json-fg-1/1.0/conf/core"]
```

Clients that build their requests from the API's definition (QGIS, GDAL, generated
clients) find every parameter there: `/ds/ogc/api` is an OpenAPI 3.0 document that lists,
per collection, the parameters the items take, such as `properties`, `lang` and the property
filters:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/ogc/api' | grep -o '"name":"properties"' | sed -n 1p
```

<!-- test: output -->
```text
"name":"properties"
```

Each feature's `id` is its IRI. A dataset started with one `--base-iri` gives the features
under it short ids instead: their IRI's part after the base, so `https://data.example.org/s1`
is `s1` and is at `…/items/s1`. An IRI's `#` (or `?`, `%`) is percent-encoded in its id,
`https://example.org/rail%23LV`, so the id can go in a URL as it is.

In a browser, the same URLs are HTML pages you can click through, starting from
<http://localhost:7878/ds/ogc>.

### Edit a layer in QGIS

A dataset you may write is also editable from QGIS (3.32 or later), through OGC API – Features
Part 4. Add the layer as above and toggle editing: adding features, moving vertices, changing
attributes and deleting features are saved to the dataset when you save the layer's edits.
A reader who may not write gets a read-only layer, and the API's conformance page and OpenAPI
definition then name no writes. QGIS finds out by asking with `OPTIONS`,
whose `Allow` lists the methods you may use:

<!-- test: run -->
```sh
curl -s -o /dev/null -D - -X OPTIONS http://localhost:7878/ds/ogc/collections/Station/items \
  | grep -i '^allow'
```

<!-- test: output -->
```text
Allow: GET, HEAD, OPTIONS, POST
```

The API's definition says the same to a client that builds its requests from it: for a caller
who may write, `/ds/ogc/api` also lists `POST` on the items and `PUT`, `PATCH` and `DELETE` on a
feature, with their bodies, `dry`, `If-Match` and answers:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/ogc/api' | grep -o '"operationId":"createFeature_Station"'
```

<!-- test: output -->
```text
"operationId":"createFeature_Station"
```

Any client can do the same: `POST` a GeoJSON feature to the items, and `PUT` (the whole
feature), `PATCH` (only the members you send, `null` removing a property) or `DELETE` a
feature at its URL. `?dry=true` checks a write and writes nothing:

<!-- test: run -->
```sh
curl -s -X PATCH -H 'Content-Type: application/geo+json' \
  'http://localhost:7878/ds/ogc/collections/Station/items/https%3A%2F%2Fexample.org%2Frail%23LV?dry=true' \
  -d '{"geometry": {"type": "Point", "coordinates": [4.7155, 50.8812]}}' | grep -o '"dry":true'
```

<!-- test: output -->
```text
"dry":true
```

- A write is a write of the [REST API](#the-rest-api) on the same record: the same access
  rights, the same check against the record's shape (what breaks it is written all the same and
  counted in `TripleTrail-Violations`, unless the dataset
  [refuses it](06-validation-and-reasoning.md#refuse-writes-that-break-the-shapes)), and the same audit log. A property is the REST key of
  the same path; one whose path is more than one property is read-only. The layer's
  queryables mark those `readOnly`, so QGIS shows them but does not let you edit them.
- A property you send back as you read it changes nothing, so a feature read without
  `properties` (its facets, an IRI as its label) can be saved as it is; a `PUT` of those
  facets leaves the other properties alone. Text with a language keeps its language; a new
  text takes the property's language, and is refused when the property has texts in several
  languages (change those with the REST API).
- The geometry is written through the shape's first geometry way when it is one property or
  two (`geo:hasGeometry/geo:asWKT`): into the feature's geometry node, or a new one for a new
  feature, and in the CRS of the literal it replaces, so data kept in a projected CRS stays in
  it. A feature without a geometry gets the CRS that all the geometries of its class are in, or
  CRS84 when they are in several; one that CRS cannot hold is refused with 422. A geometry sent back unchanged (to the centimetre) is not written again. `Content-Crs`
  says the CRS of the coordinates you send: CRS84 (the default), EPSG:4326, EPSG:3857, or for a
  `PUT` or `PATCH` the CRS that the feature's geometry is stored in. A `GET` of the feature names
  that one in the header `TripleTrail-Stored-Crs` when it is not CRS84, and gives the stored
  coordinates with `crs=` and its IRI. Coordinates sent in it are stored digit for digit. A new
  feature, or one without a geometry, takes the CRS of its class in the same way: an `OPTIONS` of
  the items, or a `GET` of the feature, names it in that header.
- Each feature has an `ETag`; a write with `If-Match` and an older tag is refused with 412, so
  two editors do not silently overwrite each other.

## Vector tiles

`/ds/tiles/all/{z}/{x}/{y}.mvt` serves Mapbox Vector Tiles, a layer per class, for MapLibre,
OpenLayers or QGIS's *Vector Tiles* source. `/ds/tiles/style.json` is a ready-made MapLibre
style of the dataset, the one the Map page draws:

<!-- test: run -->
```sh
curl -s -o tile.mvt -w '%{http_code} %{content_type}\n' http://localhost:7878/ds/tiles/all/8/131/86.mvt
```

<!-- test: output -->
```text
200 application/vnd.mapbox-vector-tile
```

An application that draws only some classes asks for them with `collection`, repeated for
several, and gets only those layers. `allZoom` draws a class at every zoom, even below the
`tts:minZoom` its shape gives it. Each name has to be a collection, and an `allZoom` one of
those asked for (or any when none are), or the answer is `400`. The layers of the whole tile,
then those of a tile of the stations alone:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/tiles/all/8/131/86.mvt | grep -ao 'Section\|Station' | sort -u
curl -s 'http://localhost:7878/ds/tiles/all/8/131/86.mvt?collection=Station' | grep -ao 'Section\|Station' | sort -u
```

<!-- test: output -->
```text
Section
Station
Station
```

Tiles of a whole country or continent stay small. Below zoom 8, a layer with more than 1,000
features in a tile is drawn coarser (512 units a side instead of 4,096), and one feature
remains where several fall on the same position. Each feature names its resource in the
attribute `iri`; in such a coarser layer it has a number instead, the feature's id, and
`/ds/tiles/iris/{collection}?id=…` gives the IRIs of numbers (the Map page asks it when you
click such a feature). From zoom 8 to 12, a feature smaller than a pixel (every station, and
lines that short) shares its pixel with the others there: one of them is sent, by its number,
and the larger features keep `iri`. From zoom 13 every feature has its `iri`; the style says
so per layer, and a shape's `tts:mergeBelow` moves that zoom (`0` sends every feature):

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/tiles/style.json | grep -o '"tripletrail:completeFrom":[0-9]*' | sort -u
```

<!-- test: output -->
```text
"tripletrail:completeFrom":13
```

The lookup works on any number; `97728579416` is the number of `ex:LV`:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/iris/Station?id=97728579416'
```

<!-- test: output -->
```text
{"97728579416":["https://example.org/rail#LV"]}
```

A client that asks for gzip gets the tiles gzipped, as it does the map's facets and searches
and the OGC API's answers; a browser always asks. Answers under 1 KB, as this network's tiles
are, go as they are:

<!-- test: run -->
```sh
curl -s -D - -o /dev/null -H 'Accept-Encoding: gzip' http://localhost:7878/ds/ogc/collections | tr -d '\r' | grep -i '^content-encoding'
```

<!-- test: output -->
```text
Content-Encoding: gzip
```

Each tile answer has an `ETag`, which changes when the data does. A browser or a cache in front
of the server sends it back in `If-None-Match`, and a tile that has not changed comes back as
`304` with no body:

<!-- test: run -->
```sh
tag=$(curl -s -D - -o /dev/null http://localhost:7878/ds/tiles/all/8/131/86.mvt | tr -d '\r' | sed -n 's/^[Ee][Tt]ag: //p')
curl -s -o /dev/null -w '%{http_code}\n' -H "If-None-Match: $tag" http://localhost:7878/ds/tiles/all/8/131/86.mvt
```

<!-- test: output -->
```text
304
```

Asked without the version below, the answers say `Cache-Control: no-cache`: a cache may keep
a tile but asks the server each time whether it is still current, which costs a few bytes.
When several users open the same view at once, the server draws each new tile once and answers
the others from its cache.

The tile URLs of `style.json` name the data they show: they end in `?v=` and the dataset's
tile version, 16 hex digits that change with every write, a change of the shapes, a restart and
a reload of the access configuration. `/ds/tiles/version` gives the current one (and the data
version to cite), so a page can tell that its tiles are of older data and move to the new
URLs. The style's tile URL has the token that endpoint gives:

<!-- test: run -->
```sh
v=$(curl -s http://localhost:7878/ds/tiles/version | sed 's/.*"tileVersion":"\([0-9a-f]*\)".*/\1/')
curl -s http://localhost:7878/ds/tiles/style.json | grep -oF "/ds/tiles/all/{z}/{x}/{y}.mvt?v=$v" | wc -l
```

<!-- test: output -->
```text
1
```

`v` is not a filter: a tile with it has the same bytes as one without, and an application that
builds its own tile URLs adds its filters after it with `&`. The map's style, facets and
search answers carry the token in a `TripleTrail-Tile-Version` header too.

Right after a write, a tile may still be drawn from the data before it, for a moment and also
under the new token. `/ds/tiles/version` says so with `"tilesBehind":true`. A page that asked for
tiles meanwhile looks again until it is `false`, and then asks for its tiles once more. The Map
page does this by itself. Without a write under way it is `false`:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/tiles/version | grep -o '"tilesBehind":[a-z]*'
```

<!-- test: output -->
```text
"tilesBehind":false
```

A tile asked with the current token may be kept for an hour without asking again
(`--tile-max-age`, see the production chapter): an anonymous caller's tile says so to a CDN or
proxy in front too, so the next visitors get it from there.

<!-- test: run -->
```sh
v=$(curl -s http://localhost:7878/ds/tiles/version | sed 's/.*"tileVersion":"\([0-9a-f]*\)".*/\1/')
curl -s -D - -o /dev/null "http://localhost:7878/ds/tiles/all/8/131/86.mvt?v=$v" | tr -d '\r' | grep -i '^cache-control'
curl -s -D - -o /dev/null http://localhost:7878/ds/tiles/all/8/131/86.mvt | tr -d '\r' | grep -i '^cache-control'
```

<!-- test: output -->
```text
Cache-Control: public, max-age=3600, immutable
Cache-Control: no-cache
```

The tiles a dataset draws at the same time share a memory budget: what they keep of the
geometries they read and draw may be 1 GB between them, or a quarter of the dataset's memory
quota (`maxMemory`, see the production chapter) when that is less. A tile takes its part as it
reads its features, so one past the budget stops reading at once. A tile that would need more on
its own is refused with `413`, which says to zoom in or give the class a `tts:minZoom`. A tile
asked for while other tiles hold the rest gets `503`: ask again a moment later. The tiles under
the budget are the same as without one.

### Narrow facets and tiles to an area, a graph or a text

`/ds/tiles/facets/{collection}` counts what the Map page's filters keep. Three more filters
work on the facets and on the tiles alike, for an application that draws its own map:

- `bbox=minLon,minLat,maxLon,maxLat` keeps the features whose geometry meets the box ("search
  in this map area");
- `graph=IRI`, repeated for several, keeps the features with triples in those named graphs
  (one source of data on the map; the dataset needs a union default graph to draw them);
- `q=words` keeps the features whose indexed text holds every word, as the map's search box
  matches: the last word as a prefix, case and accents aside. The values of the collection's
  `tts:Facet-Text` facets in the dataset's own shape set or shape pack count as its text too, also at the end of a longer path such as
  `( era:referenceBorderPoint era:borderPointId )`, so a code like a uopid finds its feature
  without `--text-properties`. A new shape set changes what is searched without a restart.
  A last word of one or two characters that starts the words of more than 10,000 texts, such
  as the `1` of `272000-1`, matches as a whole word, so that a code search stays cheap; a
  search whose words match more texts than the dataset's query memory holds answers 400,
  naming the word (see [full-text search](../full-text-search.md#short-prefixes-and-memory)).

The stations around Brussels, then those named Brussels, then Brussels-North alone:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Station?bbox=4.3,50.8,4.4,50.9' | grep -o '"features":[0-9]*'
curl -s 'http://localhost:7878/ds/tiles/facets/Station?q=brussels' | grep -o '"features":[0-9]*'
curl -s 'http://localhost:7878/ds/tiles/facets/Station?q=brussels%20no' | grep -o '"features":[0-9]*'
```

<!-- test: output -->
```text
"features":3
"features":3
"features":1
```

They combine with each other and with facet filters, and a tile asked with them
(`/ds/tiles/all/8/131/86.mvt?q=brussels`) draws only those features. A tile with `q` alone,
or with facet filters too, runs one search for the words and draws the features it finds
from the collection's facet index, as a tile without a filter is drawn: a zoomed-out tile
then reads the matches, not every feature of the collection. A tile with `graph` or `bbox`
(with or without `q` and facet filters) runs no query at all once the map is warmed: the
facet index also holds the named graphs of each feature and tests the box itself. A tile
with `area` or `datetime` is still read with a query.

A map request (a tile, facets, `/tiles/features`) or an OGC API request reads a whole
collection when no facet index answers it, for example while the warm-up still makes the
indexes. Its queries together may hold the dataset's `queryMemory`, or `--query-memory`
without one, or 1 GiB (a quarter of `maxMemory` when that is less) without either; past it
the request answers `503` instead of growing the server's memory. See the
[production chapter](13-production.md#limits).

### Filter by a spatial relation to an area

`area` goes further than a box: it keeps the features with a geometry in a relation to any
area, drawn or taken from a feature. The OGC API's items take the same parameters.

- `area`: WKT in longitude and latitude (or in the CRS it names first, as a `geo:wktLiteral`
  does), or the IRI of a resource with a geometry, such as a station or a region;
- `rel`: how a feature's geometry relates to the area. It is `intersects` by default, or
  `within`, `contains`, `touches`, `crosses`, `overlaps`, `disjoint` (none of its geometries
  meets the area) or `dwithin`;
- `dist`: metres, with `rel=dwithin`: the features at most that far from the area.

The stations in an area drawn around Mechelen and Antwerp, then those within 1.7 km and
within 2 km of Brussels-Central, named by its IRI:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Station?area=POLYGON((4.3%2050.95,%204.6%2050.95,%204.6%2051.3,%204.3%2051.3,%204.3%2050.95))' | grep -o '"features":[0-9]*'
curl -s 'http://localhost:7878/ds/tiles/facets/Station?area=https%3A%2F%2Fexample.org%2Frail%23BXC&rel=dwithin&dist=1700' | grep -o '"features":[0-9]*'
curl -s 'http://localhost:7878/ds/tiles/facets/Station?area=https%3A%2F%2Fexample.org%2Frail%23BXC&rel=dwithin&dist=2000' | grep -o '"features":[0-9]*'
```

<!-- test: output -->
```text
"features":2
"features":2
"features":3
```

The sections that touch Brussels-North (they end there), and the stations outside the area
around Mechelen and Antwerp, as GeoJSON items:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Section?area=https%3A%2F%2Fexample.org%2Frail%23BXN&rel=touches' | grep -o '"features":[0-9]*'
curl -s 'http://localhost:7878/ds/ogc/collections/Station/items?area=POLYGON((4.3%2050.95,%204.6%2050.95,%204.6%2051.3,%204.3%2051.3,%204.3%2050.95))&rel=disjoint' | grep -o '"numberReturned":[0-9]*'
```

<!-- test: output -->
```text
"features":3
"numberReturned":8
```

A bad `area`, `rel` or `dist` is a `400` that says which. The candidates come from the
spatial index, so a small area on a large dataset stays fast.

A panel that shows several layers at once asks for their facets in one request, naming each
collection: every collection's own answer comes back, with `features` their sum and `shared`
the facets they have in common (the same key), summed over them. A bare filter such as
`country=…` applies to each collection that has the facet, `Section.country=…` to one alone.
The ten stations and twelve sections:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets?collection=Station&collection=Section' | grep -o '"features":[0-9]*'
```

<!-- test: output -->
```text
"features":10
"features":12
"features":22
```

The `all` tiles take bare filters the same way, so one `country=…` narrows every layer that
has the facet without naming each collection. Here the bare `electrified=false` draws the
same tile as `Section.electrified=false`, and fewer features than no filter:

<!-- test: run -->
```sh
curl -s -o bare.mvt 'http://localhost:7878/ds/tiles/all/8/131/86.mvt?electrified=false'
curl -s -o one.mvt 'http://localhost:7878/ds/tiles/all/8/131/86.mvt?Section.electrified=false'
curl -s -o every.mvt http://localhost:7878/ds/tiles/all/8/131/86.mvt
cmp -s bare.mvt one.mvt && echo same
cmp -s bare.mvt every.mvt || echo narrower
```

<!-- test: output -->
```text
same
narrower
```

Features without a geometry are not on the map, so `features` leaves them out, but each
answer counts them apart as `unlocated`, under the same filters, for a list that shows them
too. A filter on the geometry (`bbox`, `area`) keeps none of them, and `unlocated` is then
`null`: ask again without it to count them. Every station here has a geometry:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Station' | grep -o '"unlocated":[0-9a-z]*'
curl -s 'http://localhost:7878/ds/tiles/facets/Station?bbox=4.3,50.8,4.4,50.9' | grep -o '"unlocated":[0-9a-z]*'
```

<!-- test: output -->
```text
"unlocated":0
"unlocated":null
```

### List the features the filters keep

`/ds/tiles/features` lists the features that the same filters keep, for a results list beside
the map: the collections in the order you name them, each one's features by IRI, a page of
`limit` (100 by default, at most 500) from `offset` on. Each feature has its `iri`,
`collection`, `class`, `label` and a place to put a marker, `lon` and `lat`, the centre of the
box around its geometries (`null` for one without a geometry, which the list shows too unless
a filter on the geometry leaves it out). `total` counts them all, as the facets do with
`features` and `unlocated` together, and `bbox` is the box around all of them, not only the
page, to zoom to the results. The tenth and eleventh of the ten stations and twelve sections,
an Ottignies station and a first section without a label:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/features?collection=Station&collection=Section&limit=2&offset=9' | grep -o '"total":[0-9]*\|"bbox":\[[^]]*\]\|"iri":"[^"]*"\|"label":"[^"]*"'
```

<!-- test: output -->
```text
"bbox":[3.7107,50.4687,5.5667,51.2172]
"iri":"https://example.org/rail#OTN"
"label":"Ottignies"
"iri":"https://example.org/rail#S01"
"total":22
```

The facets' filters narrow it the same way. Around Brussels, three stations and their box:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/features?collection=Station&bbox=4.3,50.8,4.4,50.9' | grep -o '"total":[0-9]*\|"bbox":\[[^]]*\]'
```

<!-- test: output -->
```text
"bbox":[4.3357,50.8355,4.3606,50.8603]
"total":3
```

A search by name lists the best matches first with `sort=match`: the features whose label is
the text itself, then the labels that start with it, then those with all its words. Accents
and punctuation don't matter, so this finds Liège-Guillemins as an equal name:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/features?collection=Station&q=liege+guillemins&sort=match' | grep -o '"label":"[^"]*"'
```

<!-- test: output -->
```text
"label":"Liège-Guillemins"
```

### Draw an area, measure and read coordinates

The Map page's **Tools** button opens a panel with three parts.

**Filter by an area** draws an area, and every layer then shows and counts only the
features in it, their filters count only those, and a layer's **OGC API**, **Copy GIS link** and **Query**
take the area along:

- **Rectangle**: two opposite corners;
- **Polygon**: its corners; click the first again, double-click or press Enter to close it;
- **Circle**: the centre, then a point on the edge;
- **Corridor**: a line, and the features within the **Distance** of it (250 m unless set).

**Keep the features whose geometry** picks the relation (`rel`): meets the area (the default),
lies within it, contains it, touches its edge, crosses it, overlaps it, lies outside it, or is
within a distance of it. **Filter by it**, beside a feature open next to the map, takes that
feature's geometry as the area, for the stations within 2 km of a station, say. **Copy WKT**
copies a drawn area, **Clear area** shows every feature again. Esc stops a drawing and
Backspace takes its last point back.

The area goes into the page's link and into the map's requests as the parameters of
[Filter by a spatial relation to an area](#filter-by-a-spatial-relation-to-an-area): a
rectangle or polygon as a `POLYGON`, a circle as its centre with `rel=dwithin` and its radius
as `dist`, a corridor as its `LINESTRING` with `rel=dwithin`, and a feature by its IRI. A
circle of 2 km round Brussels-Central, and a corridor 500 m either side of a line from
Brussels to the east:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Station?area=POINT(4.3571%2050.8455)&rel=dwithin&dist=2000' | grep -o '"features":[0-9]*'
curl -s 'http://localhost:7878/ds/tiles/facets/Section?area=LINESTRING(4.35%2050.86,%204.48%2050.90)&rel=dwithin&dist=500' | grep -o '"features":[0-9]*'
```

<!-- test: output -->
```text
"features":3
"features":3
```

In a layer's **OGC API** and **Copy GIS link**, a drawn rectangle or polygon goes into the
CQL2 `filter` instead (`S_INTERSECTS`, `S_WITHIN`, … on `geometry`), so QGIS or any other
OGC API client reads it as a standard filter. "Lies outside it", a circle, a corridor, a
feature or another layer has no CQL2 form and stays `area=`: outside keeps a feature when
none of its geometries meets the area, and a CQL2 filter holds when any one of them does. Both
are as quick as `bbox`: TripleTrail finds the features near the area with its spatial index
first. The stations within the area around Mechelen and Antwerp, either way:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/ogc/collections/Station/items?filter=S_WITHIN(geometry,%20POLYGON((4.3%2050.95,%204.6%2050.95,%204.6%2051.3,%204.3%2051.3,%204.3%2050.95)))' | grep -o '"numberReturned":[0-9]*'
curl -s 'http://localhost:7878/ds/ogc/collections/Station/items?area=POLYGON((4.3%2050.95,%204.6%2050.95,%204.6%2051.3,%204.3%2051.3,%204.3%2050.95))&rel=within' | grep -o '"numberReturned":[0-9]*'
```

<!-- test: output -->
```text
"numberReturned":2
"numberReturned":2
```

**Or the features of** a layer selects by location: the features of that layer, as its own
filters keep them, are the area (`area=layer:{id}`, with the layer's filters as
`{id}.{key}=…`), and each feature is taken against every one of them but itself. The
stations at the ends of a section without electrification, and the stations within 2 km of
another station:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Station?area=layer:Section&Section.electrified=false' | grep -o '"features":[0-9]*'
curl -s 'http://localhost:7878/ds/tiles/facets/Station?area=layer:Station&rel=dwithin&dist=2000' | grep -o '"features":[0-9]*'
```

<!-- test: output -->
```text
"features":2
"features":3
```

**Measure** draws a line, with its length and each leg's length and bearing ("43.0 km · 90°
E"), or an area, with its size and perimeter. Lengths and areas are on the Earth's sphere,
not on the flat map, so they hold far from the equator too. A measurement stays on the map
until the next one, or **Clear**; it does not filter anything.

**Coordinates** shows the latitude and longitude under the pointer, and **Copy a point**
copies the next point clicked as WKT (`POINT(4.3571 50.8455)`), for a query or a GIS. With an
EPSG code in **Also in EPSG** (31370 for the Belgian Lambert 72, say; the browser remembers
it), the panel also shows the point in that CRS, and copies it there as a `geo:wktLiteral`
with the CRS first. The server transforms it, as `geof:transform` does in a query:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/sparql -H 'Accept: text/csv' --data-urlencode \
  'query=SELECT (<http://www.opengis.net/def/function/geosparql/transform>("POINT(4.3571 50.8455)"^^<http://www.opengis.net/ont/geosparql#wktLiteral>, <http://www.opengis.net/def/crs/EPSG/0/31370>) AS ?w) {}'
```

<!-- test: output -->
```text
w
<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149179.33117414662 170566.00660707802)
```

### Count the classes of a coloured map

With `color={key}` naming a range facet, as the map's **Colour by** sends it, that facet comes
with its `classes`: the colours its key shows, each with the `count` of features drawn in it
under the filters (a feature by its highest number, as its tiles colour it). They are the
shape's `tts:colorClasses`, else up to eight of one round width over the values, as the map
makes them. The sections by length, 2 to 64 km, in classes of 20 km:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Section?color=lengthKm' | grep -o '"classes":\[[^]]*\]'
```

<!-- test: output -->
```text
"classes":[{"count":3,"label":null,"upTo":20.0},{"count":5,"label":null,"upTo":40.0},{"count":3,"label":null,"upTo":60.0},{"count":1,"label":null,"upTo":null}]
```

The features with no number, drawn grey, are `features` less the classes' counts. A values facet
needs nothing more: its `values` already count the features of each colour.

A range facet with `tts:colorClasses` has these counts without `color` too, under the other
facets' filters as its `min` and `max` are, so a legend can show them before the map is
coloured. Its `withValue` is how many features have a number, the sum of the classes'
counts; `count` also counts the features whose only value is no number. For a range facet
without colour classes, `bins=N` (2 to 50) asks for `N` classes of even width from `min` to
`max`, each with its `count`. The sections' lengths in four bins:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Section?bins=4' | grep -o '"classes":\[[^]]*\]'
curl -s 'http://localhost:7878/ds/tiles/facets/Section?bins=4' | grep -o '"withValue":[0-9]*'
```

<!-- test: output -->
```text
"classes":[{"count":2,"label":null,"upTo":17.5},{"count":6,"label":null,"upTo":33.0},{"count":0,"label":null,"upTo":48.5},{"count":4,"label":null,"upTo":null}]
"withValue":12
```

### Add up a number of the features

The counts of the facets say how many sections have each value. `measure=sum:lengthKm` adds up what
these sections declare as their length, in `sums` beside each count. It takes the key of any facet
of numbers. The sections by whether they are electrified, then all of them:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Section?measure=sum:lengthKm' | grep -o '"count":[0-9]*,"label":null,"sums":{"lengthKm":{[^}]*}[^}]*}}},"value":"\(true\|false\)"'
curl -s 'http://localhost:7878/ds/tiles/facets/Section?measure=sum:lengthKm,length' | grep -o '"features":[0-9]*,"km":[0-9.]*\|"sums":{[^}]*}[^}]*}}},"unl' | tail -n 2
```

<!-- test: output -->
```text
"count":11,"label":null,"sums":{"lengthKm":{"none":{"count":0},"sum":343.0,"zero":{"count":0}}},"value":"true"
"count":1,"label":null,"sums":{"lengthKm":{"none":{"count":0},"sum":60.0,"zero":{"count":0}}},"value":"false"
"features":12,"km":370.61
"sums":{"lengthKm":{"none":{"count":0,"km":0.0},"sum":403.0,"zero":{"count":0,"km":0.0}}},"unl
```

`sum` is in the facet's own unit and counts each feature once, by its highest number. `none` are the
features without a number and `zero` those whose number is 0. With `length` in the list too, both
have the kilometres of just those features as they are drawn, to add to the sum when the facet is in
kilometres. Dates and years are not added up. Several sums go in one request:
`measure=sum:lengthKm,sum:maxSpeed`.

### Carry more facets on each feature

A tile coloured by a facet gives each feature its value as `value`. To draw a second facet too,
such as a halo for data quality while the colour shows the speed, `prop.{collection}={key}`
adds that facet's value as a property named after its key. It can be repeated, for several
facets. On a collection's own tile it is `prop={key}`. The sections coloured by their speed,
with whether they are electrified:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/all/8/131/86.mvt?color.Section=maxSpeed&prop.Section=electrified' | grep -ao 'value\|electrified' | sort -u
```

<!-- test: output -->
```text
electrified
value
```

A feature with more than one value of a values facet, such as a track with two gauges, gets
`__mixed__`, in `value` and in a `prop.` property alike, at every zoom. A range facet gives the
feature's highest number, as its colour does. A key that is no values or range facet of the
collection is left out, as for `color`.

## The REST API

`/ds/api/v1` is a JSON API for developers: one list per class, records by id, with an OpenAPI
definition at `/ds/api/openapi.json` (or `.yaml`). Records are JSON-LD, so they are still RDF; `f=json`
gives plain JSON, `f=geojson` features and `f=csv` a table for a spreadsheet:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/api/v1/Station?f=csv&q=brussels'
```

<!-- test: output unordered -->
```text
id,type,hasGeometry,label,code
https://example.org/rail#BXS,https://example.org/rail#Station,,Brussels-South,BXS
https://example.org/rail#BXC,https://example.org/rail#Station,,Brussels-Central,BXC
https://example.org/rail#BXN,https://example.org/rail#Station,,Brussels-North,BXN
```

`q` searches the labels, `?code=LV` filters on a property, `bbox` on the geometry, and
`limit` and `offset` page through the records. A page holds at most 200,000 values: one with
more answers `413` with a `limit` that fits, and it says so quickly, after counting the
values of the first records, rather than after reading the whole page. A page costs about
the same however many keys its class has: TripleTrail reads all of a record's predicates at
once rather than one key at a time.

### The API page

To try the API in a browser, open the **API** tab, in the admin UI
([http://localhost:7878/$/ui/api/ds](http://localhost:7878/$/ui/api/ds)) or in the tools app
([http://localhost:7878/~/ds/api](http://localhost:7878/~/ds/api)). It shows every list and
record of the OpenAPI definition in Swagger UI, and **Try it out** sends a request and shows
the answer. The requests go out as the page's own do: with your sign-in (the admin UI's token
and **View as**, or the tools app's key) and, in the tools app, with the dataset's shapes
profile. On a server with tokens, a lock marks each request that takes one, and **Authorize**
takes another token than the page's. Swagger UI links the definition as JSON under its title, the bar above it as YAML
and the GraphQL page. In a dark theme Swagger UI is dark too.

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' 'http://localhost:7878/$/ui/api/ds'
curl -s -o /dev/null -w '%{http_code}\n' 'http://localhost:7878/~/ds/api'
```

<!-- test: output -->
```text
200
200
```

`/ds/api/v1` names the page as `docs`: the admin UI's when the server has it, else the tools
app's. With `--tools-config`, a dataset whose `tools` leave out `api` has no API page in the
tools app; its API answers as before.

Tools that want the definition as a file, such as client generators and linters, get it as
JSON or YAML:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/api/openapi.yaml | grep '^openapi'
```

<!-- test: output -->
```text
openapi: 3.1.0
```

Each class has three schemas there: `Station` for a record as it is read, `StationInput` for the
body of a `POST` or `PUT`, and `StationPatch` for that of a `PATCH`. So a generated client can
send only the keys that it wants to write.

The API writes too. `POST` adds a record, with its IRI as `id`; `PATCH` changes the keys it
names, `PUT` replaces them all and `DELETE` removes the record:

<!-- test: run -->
```sh
curl -s -X POST http://localhost:7878/ds/api/v1/Station -H 'Content-Type: application/json' \
  -d '{"id": "https://example.org/rail#HAL", "label": "Halle", "code": "HAL"}'
```

<!-- test: output contains -->
```text
"code":"HAL","id":"https://example.org/rail#HAL","label":"Halle"
```

Numbers keep the digits you write them with, also `0.0000001` and those with more than 15 digits.

A value that cannot be written at all, such as a number for a key of text, is refused (422),
with the reason per key, and nothing is written:

<!-- test: run -->
```sh
curl -s -X PATCH http://localhost:7878/ds/api/v1/Station/https%3A%2F%2Fexample.org%2Frail%23HAL \
  -H 'Content-Type: application/json' -d '{"code": 5}'
```

<!-- test: output contains -->
```text
{"errors":[{"key":"code","message":"Expects a string","value":5}],"status":422
```

A record that you read and send back with `PUT` stays as it was, with what the record does not
show. The stations' geometries, for example, are blank nodes without a shape, which a record leaves
out:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/api/v1/Station/https%3A%2F%2Fexample.org%2Frail%23LV > leuven.json
curl -s -o /dev/null -w '%{http_code}\n' -X PUT -H 'Content-Type: application/json' \
  http://localhost:7878/ds/api/v1/Station/https%3A%2F%2Fexample.org%2Frail%23LV -d @leuven.json
curl -s http://localhost:7878/ds/query -H 'Accept: text/csv' --data-urlencode 'query=
  PREFIX ex: <https://example.org/rail#> PREFIX geo: <http://www.opengis.net/ont/geosparql#>
  SELECT ?wkt WHERE { ex:LV geo:hasGeometry/geo:asWKT ?wkt }'
```

<!-- test: output -->
```text
200
wkt
POINT(4.7158 50.8813)
```

A `PUT` that would delete something the record does not show is refused (422), with the key.

Every error of the REST API, and of the OGC API, is such a problem (RFC 9457): its `detail`
says what is wrong, here a record that is not there:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/api/v1/Station/https%3A%2F%2Fexample.org%2Frail%23NOPE
```

<!-- test: output -->
```text
{"detail":"No record https://example.org/rail#NOPE in Station","status":404,"title":"Not Found","type":"about:blank"}
```

A key that holds whole numbers and decimals side by side (`12` and `3.5`) is a number too: `18` is
stored as a whole number and `3.5` as a decimal, also when they are sent as text, and `"heavy"` is
refused. In the same way a key that holds dates with and without a time takes both `2026-12-24` and
`2026-12-24T08:00:00Z`, and refuses any other text.

The generated shapes describe the data as it is, so they only decide how values are read. Once
the dataset has shapes of its own, every write is checked against the record's shape:
`sh:minCount`, `sh:in`, `sh:class` and the rest of SHACL, with your `sh:message`s (in the language of the request's
`Accept-Language`, where a shape has them in several). A record that breaks its shape is written all the same, and flagged: the answer has a
`TripleTrail-Violations` header with how many violations it has, and a dry run (below) lists
them. If the shapes themselves have a mistake and can't be used, that list holds one item with
the constraint `notChecked` and the reason. GraphQL mutations return the record with the
violations as an error beside it.

A dataset can also [refuse such writes](06-validation-and-reasoning.md#refuse-writes-that-break-the-shapes).
The REST API then answers 422 and names the record, the key and the value of each violation, a
batch or a CSV import does so at the operation or the row, and a GraphQL error has the code
`SHAPES_VIOLATED`. A dry run answers 200 with `"refused": true`.

A record
comes with an `ETag`: send it back as `If-Match`, and the write is refused (412) if someone
changed the record since you read it. A tag that is no longer the record's is refused:

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' -X PATCH \
  http://localhost:7878/ds/api/v1/Station/https%3A%2F%2Fexample.org%2Frail%23HAL \
  -H 'Content-Type: application/json' -H 'If-Match: "0000000000000000"' -d '{"label": "Hal"}'
```

<!-- test: output -->
```text
412
```

`?dry=true` runs every check of a write and writes nothing, so a form can show what is wrong
before it saves: a write that would be refused answers as the write would (422), and one that
would be written answers 200 with the record's shape `violations` (the same items as a 422's
`errors`; none here, as the sample network has only generated shapes). A record without `id` gets one: from the shape's `tts:iriTemplate` (such as
`https://example.org/rail#{code}`, where `{code}` is the new record's code and `{uuid}` a
random UUID), else `urn:uuid:` and a random UUID:

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/ds/api/v1/Station?dry=true' \
  -H 'Content-Type: application/json' -d '{"label": "Vilvoorde", "code": "VV"}' \
  | grep -o '"dry":true\|"violations":\[[^]]*\]'
```

<!-- test: output -->
```text
"dry":true
"violations":[]
```

A dry `DELETE` also says how many links to the record would be left (`referencedBy`), and what
stays of the record when it has values that its class's keys don't show (`stays`). The
API's definition (`/ds/api/openapi.json`) lists `dry` and `timeout` on every write, with the
dry run's 200, so a client generated from it can make dry runs too.

To write many records at once, as a grid of edits or an imported file does, send them to
`/ds/api/batch` as a list of operations, each the method, dataset, `id` and `record` its own
request would have. The batch is one transaction: when one operation cannot be written,
nothing is. Here Halle goes and Vilvoorde comes in its place, and the answer gives each
operation's status, as its own request would:

<!-- test: run -->
```sh
curl -s -X POST http://localhost:7878/ds/api/batch -H 'Content-Type: application/json' -d '{"operations": [
  {"method": "POST", "dataset": "Station", "record": {"id": "https://example.org/rail#VV", "label": "Vilvoorde", "code": "VV"}},
  {"method": "DELETE", "dataset": "Station", "id": "https://example.org/rail#HAL"}]}' \
  | grep -o '"index":[0-9]*,"record\|"index":[0-9]*,"status":[0-9]*\|"status":[0-9]*'
```

<!-- test: output -->
```text
"index":0,"record
"status":201
"index":1,"status":204
```

When an operation fails, the answer has its status (here 404, for a record that is not there),
the operations that would have been written say 424, and nothing changed:

<!-- test: run -->
```sh
curl -s -X POST http://localhost:7878/ds/api/batch -H 'Content-Type: application/json' -d '{"operations": [
  {"method": "PATCH", "dataset": "Station", "id": "https://example.org/rail#VV", "record": {"label": "Vilvoorde-Centrum"}},
  {"method": "PATCH", "dataset": "Station", "id": "https://example.org/rail#NOPE", "record": {"label": "Nowhere"}}]}'
```

<!-- test: output -->
```text
{"detail":"Operation 1 cannot be written, so nothing was","results":[{"index":0,"message":"Not written: operation 1 cannot be","status":424},{"index":1,"message":"No record <https://example.org/rail#NOPE> in Station","status":404}],"written":false}
```

A CSV file is imported the same way, in one transaction, through `/ds/api/import`: the file's
text in `csv`, the class's dataset in `dataset`, and in `columns` the key of each column that is
not named as one (`null` leaves a column out). With `?dry=true` it says per row what it would
do and writes nothing. Here Vilvoorde gets a new code and Aalst comes in, and the `Name` column
is the label:

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/ds/api/import?dry=true' -H 'Content-Type: application/json' -d '{
  "dataset": "Station", "columns": {"Name": "label"},
  "csv": "id,Name,code\nhttps://example.org/rail#VV,,VIL\nhttps://example.org/rail#AL,Aalst,AL\n"}' \
  | grep -o '"created":[0-9]*\|"rejected":[0-9]*\|"action":"[a-z]*"\|"updated":[0-9]*'
```

<!-- test: output -->
```text
"created":1
"rejected":0
"action":"update"
"action":"create"
"updated":1
```

Without `?dry=true` the rows are written, all or nothing; a row that cannot be written is listed
with `"action": "reject"`, its status and why, and nothing is written.

A spreadsheet names a section's stations by their codes, not their IRIs. A link column then says
which key of the stations it holds, `{"key": "from", "match": "code"}`, and each code is looked
up; one that no station has, or more than one has, rejects its row:

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/ds/api/import?dry=true' -H 'Content-Type: application/json' -d '{
  "dataset": "Section", "columns": {"From": {"key": "from", "match": "code"}, "To": {"key": "to", "match": "label"}},
  "csv": "line,From,To\n36,BXN,Leuven\n37,XYZ,Leuven\n"}' \
  | grep -o '"action":"[a-z]*"\|"message":"no [^"]*"'
```

<!-- test: output -->
```text
"action":"create"
"action":"reject"
"message":"no Station has code XYZ"
```

The geometry comes from columns too, named in `geometry`: `{"lat": "Lat", "lon": "Lon"}` for
WGS 84 degrees, `{"x": "X", "y": "Y", "crs": "EPSG:31370"}` for coordinates in another system,
or `{"wkt": "Geometry"}` (with an optional `crs`). The dry run gives each row's geometry in
WGS 84; a point outside the system's area rejects its row. A station given in Belgian Lambert 72
is kept in the coordinate system the class's geometries are in, here WGS 84 (also used when they
are in several):

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/ds/api/import?dry=true' -H 'Content-Type: application/json' -d '{
  "dataset": "Station", "geometry": {"x": "X", "y": "Y", "crs": "EPSG:31370"},
  "csv": "label,code,X,Y\nPalace,PAL,149000,170000\nNowhere,NWH,4.35,50.85\n"}' \
  | grep -o '"geometry":"[^"]*"\|"message":"[^"]*area[^"]*"' | sort -u
```

<!-- test: output -->
```text
"geometry":"POINT(4.3545552 50.8404116)"
"message":"4.35 50.85 lies outside the area of EPSG:31370 (BD72 / Belgian Lambert 72)"
```

A value that is a blank node of a class with a shape, such as an address
(`ex:address [ a ex:Address ; ex:city "Gent" ]`), comes inside the record as an object with
that shape's keys: `"address": {"type": "…Address", "city": "Gent"}`. Write it the same way:
an object without an `id` becomes a new blank node, and the one it replaces goes, with
everything below it.

## GraphQL

The same lists and records answer GraphQL at `/ds/graphql`, for front ends that ask for
exactly the keys they show. Each class is a list (`stations`) and a field for one record
(`station(id: …)`); a list takes `first` and `after` to page, `filter` on keys, `q` and
`bbox`, as the REST API does:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/graphql -H 'Content-Type: application/json' \
  -d '{"query": "{ stations(filter: {code: \"BXS\"}) { nodes { label code } } }"}'
```

<!-- test: output -->
```text
{"data":{"stations":{"nodes":[{"label":"Brussels-South","code":"BXS"}]}}}
```

To page, a client asks for `pageInfo` and sends its `endCursor` back as `after`. With the cursor
in a variable, the first page simply leaves the variable out:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/graphql -H 'Content-Type: application/json' \
  -d '{"query": "query Page($after: String) { stations(first: 2, after: $after) { pageInfo { hasNextPage endCursor } } }", "variables": {}}'
```

<!-- test: output -->
```text
{"data":{"stations":{"pageInfo":{"hasNextPage":true,"endCursor":"1"}}}}
```

The next page sends `{"after": "1"}` as its variables.

GraphQL's `Int` holds 32 bits, and its `Float` no `NaN`. A value that does not fit its field, such
as an `xsd:integer` of 3,000,000,000, is `null` in the answer, and an entry in `errors` gives its
path and, under `extensions.value`, the value itself. Data typed `xsd:long` has a type of its own,
`Long`, for whole numbers of up to 64 bits.

TripleTrail reads only the keys the query asks for, so a list of a hundred records with only
their labels comes back quickly even when their class has a hundred keys. A reference is an
object: ask for its keys, and TripleTrail reads the records it refers to, one query per level
however many records the list has. A request has the query timeout as a whole and reads at
most 500,000 values, so a query that follows references back and forth many levels deep gets
an error rather than a huge answer: ask for fewer records or levels.

### The GraphQL page

To write GraphQL queries in a browser, open the **GraphQL** tab, in the admin UI
([http://localhost:7878/$/ui/graphql/ds](http://localhost:7878/$/ui/graphql/ds)) or in the
tools app ([http://localhost:7878/~/ds/graphql](http://localhost:7878/~/ds/graphql)). A
browser that opens the endpoint itself, `/ds/graphql`, is sent there too: to the admin UI's
page, or to the tools app's when the server has only that.

<!-- test: run -->
```sh
curl -s -o /dev/null -D - -H 'Accept: text/html' http://localhost:7878/ds/graphql | grep -i '^location'
```

<!-- test: output contains -->
```text
/$/ui/graphql/ds
```

The page has three panes:

- **Schema**: each class as a list (`stations`) and a field for one record (`station`), with
  their arguments and keys. **Use as query** writes a query for it.
- **Query**: the editor, with **Variables** (JSON) below it. It knows the dataset's schema:
  Ctrl+Space lists the fields, arguments and types that fit where the cursor is, with their
  descriptions, and a field or argument the schema does not have is underlined in red before
  you run anything. Ctrl+click (Cmd+click on a Mac) on a field opens it in the Schema pane.
  **Prettify** lays the query out again (it drops comments).
- **Answer**: the JSON that **Run** (or Ctrl+Enter) brings back, and how long it took.

On a first visit the editor holds the first example. **Examples** has more, written from the
dataset's own schema and first records, so each runs as it is: the first ten records of a
class with the keys they have, one record by its IRI (as a variable), a filter on a key, a text search, pages with
`first` and `after`, a reference followed to the record it refers to, and the schema's own
types. On the sample network, the filter example is the query above:
`stations(filter: { code: "BXS" })`. The editor keeps your query and variables per dataset in
the browser. Requests go out as the other tools' do: with your sign-in and, in the tools app,
the dataset's shapes profile. The **REST API** button opens the same records on
[the API page](#the-api-page). With `--tools-config`, a dataset whose `tools` leave out
`graphql` has no GraphQL page in the tools app; its endpoint answers as before.

### Write records with mutations

Each class also has three mutations, which write as the REST API does: `createStation`,
`updateStation` (only the keys you give; `null` removes a key's values) and `deleteStation`.
A record is a `JSON` value with the REST API's keys, so a key that is not a GraphQL name
still works. A mutation is sent with `POST`, and needs the same rights as a SPARQL update:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/graphql -H 'Content-Type: application/json' -d '{
  "query": "mutation($r: JSON!) { createStation(record: $r) { id label code } }",
  "variables": {"r": {"id": "https://example.org/rail#LUX", "label": "Luxembourg", "code": "LUX"}}}'
```

<!-- test: output -->
```text
{"data":{"createStation":{"id":"https://example.org/rail#LUX","label":"Luxembourg","code":"LUX"}}}
```

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/graphql -H 'Content-Type: application/json' \
  -d '{"query": "mutation { deleteStation(id: \"https://example.org/rail#LUX\") }"}'
```

<!-- test: output -->
```text
{"data":{"deleteStation":"https://example.org/rail#LUX"}}
```

Create and update answer the record as it now is, with the keys you ask for. The record is
checked against the dataset's own shapes (see [Make it yours](#make-it-yours-shapes)): one that
breaks them is written all the same, and an error beside the data flags it, naming each key and
what is wrong with it (`tracks: A station has at least one track`), with the full violations
under `extensions.violations`. A value that cannot be written at all changes nothing, and the
error says why. So does a dataset that
[refuses writes that break its shapes](06-validation-and-reasoning.md#refuse-writes-that-break-the-shapes),
with the code `SHAPES_VIOLATED` under `extensions`.

## From JavaScript

For a web page or a Node service that speaks SPARQL, the repository has a small client in
`clients/js`, with no dependencies: queries (`select`, `ask`, `construct`), updates, the
Graph Store Protocol (`graphs.get`, `put`, `post`, `delete`) and the admin API. It is on npm:
`npm install @matdata/tripletrail-client`, then import from `"@matdata/tripletrail-client"`.
This script, run from a checkout, imports it by its path instead, and lists the stations with
their codes, as plain values:

<!-- test: file stations.mjs -->
```js
import { TripleTrail, toValues } from "./clients/js/src/index.js";

const rail = new TripleTrail("http://localhost:7878", { dataset: "ds" });
const result = await rail.select(`
  PREFIX ex: <https://example.org/rail#>
  PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
  SELECT ?code ?label { ?s a ex:Station ; ex:code ?code ; rdfs:label ?label }
  ORDER BY ?code LIMIT 3`);
for (const { code, label } of toValues(result)) console.log(code, label);
```

`node stations.mjs` prints (the client's tests run this script against the sample data):

<!-- output of stations.mjs: checked by the tests in clients/js -->
```text
ANT Antwerp-Central
BXC Brussels-Central
BXN Brussels-North
```

Don't paste what a user typed into the text of a query: a quote or a `}` in it would change the
query. Give it in `bindings`, by the name of a variable, as a `literal` (text, a number or a
boolean) or an `iri`. This script looks up the station whose code is its first argument:

<!-- test: file station.mjs -->
```js
import { TripleTrail, iri, literal, toValues } from "./clients/js/src/index.js";

const rail = new TripleTrail("http://localhost:7878", { dataset: "ds" });
const query = `
  PREFIX ex: <https://example.org/rail#>
  PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
  SELECT ?label { ?s a ?class ; ex:code ?code ; rdfs:label ?label }`;
const result = await rail.select(query, {
  bindings: { code: literal(process.argv[2]), class: iri("https://example.org/rail#Station") },
});
console.log(toValues(result));
```

`node station.mjs BXC` prints:

<!-- output of station.mjs: checked by the tests in clients/js -->
```text
[ { label: 'Brussels-Central' } ]
```

An `update` takes `bindings` too. Text in a language is `literal("Gare", "fr")`, a date
`literal("2026-12-24", iri("http://www.w3.org/2001/XMLSchema#date"))`. A missing value, and an
option that a call doesn't have, is an error, so a misspelt name never answers every row.

Give `token` (sent as `Authorization: Bearer`) or `apiKey` (`X-API-Key`) to a dataset that
needs one. A refused request throws a `TripleTrailError` with the HTTP `status` and the server's
message (`timedOut` is true when the query's timeout passed), and `toValue` turns a term into a number, a boolean or text. In Node, `graphs.put` and
`graphs.post` take a stream such as `fs.createReadStream("network.ttl")`, so a large file loads
without being read into memory first. A web page served from another
origin can call the server only when it was started with `--cors <origin>` (the page's
origin, such as `--cors https://app.example`). See
[the JavaScript client](../library.md#javascript-client).

## AI agents: MCP

An AI agent or assistant that speaks the [Model Context Protocol](https://modelcontextprotocol.io)
can read a dataset through tools instead of guessing SPARQL endpoints. Start the server with
`--mcp`, and each dataset answers MCP at `/ds/mcp` (streamable HTTP, JSON-RPC over `POST`):

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --mcp
```

Give your MCP client that URL, `http://localhost:7878/ds/mcp`, with an API key or token header
when the dataset needs one. It lists the tools:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/mcp -H 'Content-Type: application/json' \
  -d '{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}' | grep -o '"name":"[a-z_]*"'
```

<!-- test: output -->
```text
"name":"sparql_query"
"name":"describe"
"name":"search"
"name":"list_shapes"
"name":"shape"
"name":"dataset_summary"
"name":"example_queries"
"name":"result_rows"
"name":"list_datasets"
```

The server's instructions, which the client gets when it connects, tell the agent where to
start on a dataset it doesn't know: `dataset_summary` says what the dataset holds, its classes
with their instance counts and its properties, most used first:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/mcp -H 'Content-Type: application/json' -d '{
  "jsonrpc": "2.0", "id": 2, "method": "tools/call",
  "params": {"name": "dataset_summary", "arguments": {}}}' \
  | grep -o '\\"instances\\":[0-9]*,\\"iri\\":\\"[^\\]*'
```

<!-- test: output -->
```text
\"instances\":12,\"iri\":\"https://example.org/rail#Section
\"instances\":10,\"iri\":\"https://example.org/rail#Station
```

`example_queries` gives the queries you put on the Query page
([`--examples`](../server.md#branding)), for the agent to start from. `list_shapes` and
`shape` tell the agent what the data looks like (the dataset's shapes, or the
ones TripleTrail generated), `search` finds resources by their labels, `describe` gives the
triples about one resource, and `sparql_query` runs a query:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/mcp -H 'Content-Type: application/json' -d '{
  "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "sparql_query",
  "arguments": {"query": "PREFIX ex: <https://example.org/rail#> SELECT ?code { ?s ex:code ?code } ORDER BY ?code LIMIT 2"}}}' \
  | grep -o '\\"value\\":\\"[A-Z]*\\"'
```

<!-- test: output -->
```text
\"value\":\"ANT\"
\"value\":\"BXC\"
```

The tools only read: an update is refused. They keep to what the caller may read, as a query
does (the [graphs and rows](12-access-control.md) of their key or token), with the server's
query timeout. An answer holds at most 1,000 rows. A larger SELECT answer ends with a handle,
and `result_rows` reads the next rows with it, a page at a time, so the agent's context stays
small. The endpoint is off unless you ask for it. See [MCP](../server.md#mcp).

## Make it yours: shapes

The map, the describe pages and both APIs read the dataset's shapes:
`/$/datasets/ds/shapes` shows the ones TripleTrail generated. Generated shapes use the data's own
names (`Section`, `maxSpeed`). A dataset can have shapes of its own, written in SHACL with a
few `tts:` annotations, to choose the classes, their names and keys, colours, which
properties are filters, the order of rows on a page and units. Develop them in the
[Workbench](09-workbench.md) and **Promote** them to the dataset, or keep them in a git
repository the server pulls from. See [shapes](../server.md#shapes).

### Shapes that come with the data

When the data itself holds SHACL shapes, such as a model delivered with its shapes, the
readers use them where they are, with no import step. Put a shape for sections in a graph of
its own:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/update --data-urlencode 'update=PREFIX ex: <https://example.org/rail#>
PREFIX sh: <http://www.w3.org/ns/shacl#>
PREFIX tts: <http://w3id.org/tripletrail/shapes#>
INSERT DATA { GRAPH <urn:model> {
  ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; tts:color "#cc3300" } }'
curl -s -D - -o /dev/null 'http://localhost:7878/$/datasets/ds/shapes?reader=map' | grep -i '^tripletrail-shapes'
```

<!-- test: output contains -->
```text
dataShapes=1
```

The map now draws sections in that colour, and the [Shapes page](#the-shapes-page) lists the
shape under **From the data**, saying which graph holds it. A change to the shape is a change to the data: an
update that edits or deletes it changes what the map, the APIs and the describe pages read at
their next request. Shapes in the data sit above a [pack](#shape-packs) and below the
dataset's own set, so what is saved to that set still wins. A caller reads the shapes of the
graphs they may read.

You can change such a shape without writing SPARQL. On the Shapes page, its **Properties** tab
asks where to save its changes: to the graph that holds it (the default), or to the dataset's
own set, over the data's shape. Before a save to the graph, the page names the graph and asks
you to confirm, because the data keeps no versions of its shapes: there is no undo. The shape
is read-only, with the reason, when you may not write its graph or when several graphs hold
it, and so is a property that another shape shares. If someone changed the shape after the page
read it, nothing is written and your changes stay on the page: **Read the shape again** shows it
as it is now with your changes over it, and you can save then.

A property you add to such a shape on the [Diagram](#the-shapes-page) is saved to the same graph. When
the shape can't be changed there, or you chose the own set for it, the form says that the
property goes to the own set instead.

A script does the same with a `PATCH`:

<!-- test: run -->
```sh
curl -s -X PATCH 'http://localhost:7878/ds/data-shape?shape=https%3A%2F%2Fexample.org%2Frail%23SectionShape' -d '{"changes": [
  {"shape": "https://example.org/rail#SectionShape", "setting": "color", "value": "#0055aa"}]}'
```

<!-- test: output contains -->
```text
"added":1
```

Take the shape out again for the rest of this chapter:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/update --data-urlencode 'update=DROP GRAPH <urn:model>'
```

See [shapes in the data](../server.md#shapes-in-the-data).

### Shape packs

Shapes written once for a kind of data (a rail standard, your company's model) can be
installed on every dataset that holds it, as a **shape pack**. The pack goes on top of the
generated shapes, and the dataset's own shapes on top of the pack, so one dataset can still
change a class the pack describes. Packs are kept with the dataset's files, so the server
needs a `--location`:

<!-- test: run -->
```sh
tripletrail load --location db --dataset ds network.ttl
```

<!-- test: serve -->
```sh
tripletrail serve --location db --dataset ds
```

A pack has a name, a version and its Turtle files. This one draws stations in red. Its shape
`tts:refines` the generated one for stations, which keeps the geometry and facets it found;
without that, it would replace it:

<!-- test: file pack.json -->
```json
{"name": "rail", "version": "1.0",
 "files": {"Station.ttl": "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . <https://example.org/pack/rail#Station> a sh:NodeShape ; sh:targetClass <https://example.org/rail#Station> ; tts:refines true ; tts:color \"#d62728\" ."}}
```

<!-- test: run -->
```sh
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/pack' --data-binary @pack.json
echo
curl -s -D - -o /dev/null 'http://localhost:7878/$/datasets/ds/shapes' | grep -i '^tripletrail-shapes'
```

<!-- test: output -->
```text
{"files":1,"name":"rail","replaced":null,"version":"1.0"}
TripleTrail-Shapes: pack rail@1.0
```

The Map page now draws stations in red. Installing version `1.1` later replaces the pack and
keeps the dataset's own shapes, and `DELETE` on the same address removes it.

A pack can keep the generated layers off the map. The generated shapes add one for every
other class with a geometry: in RINF, the references and coordinates between the features. A
set that names `tts:Reader-Map` with `tts:hidesGenerated`, about itself (a `tts:ShapeSet`),
shows only its own classes on the map, and the OGC API and describe pages still have the
others. A generated shape stays when the set (or the dataset's own set) has a node shape for its
class, whatever that shape is called.
Version 1.1 of the pack, with that one more file, draws the stations alone, while the OGC API still serves
the sections:

<!-- test: file only-pack.json -->
```json
{"name": "rail", "version": "1.1",
 "files": {"_set.ttl": "@prefix tts: <http://w3id.org/tripletrail/shapes#> . <https://example.org/pack/rail> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .",
           "Station.ttl": "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . <https://example.org/pack/rail#Station> a sh:NodeShape ; sh:targetClass <https://example.org/rail#Station> ; tts:refines true ; tts:color \"#d62728\" ."}}
```

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/style.json' | grep -o '"tripletrail:collections":.*' | grep -o '"id":"[^"]*"'
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/pack' --data-binary @only-pack.json > /dev/null
echo after:
curl -s 'http://localhost:7878/ds/tiles/style.json' | grep -o '"tripletrail:collections":.*' | grep -o '"id":"[^"]*"'
echo OGC API:
curl -s 'http://localhost:7878/ds/ogc/collections' | grep -o '"id":"Section"' | sed -n 1p
```

<!-- test: output -->
```text
"id":"Section"
"id":"Station"
after:
"id":"Station"
OGC API:
"id":"Section"
```

A dataset can go further and show only the classes that have a shape, to every reader at once:
the map, Search, Records, the OGC API, the REST and GraphQL APIs and the AI. That suits a
curated model, whose APIs should not grow a collection or a type each time a load brings a new
`rdf:type`. A class has a shape when a node shape of the pack or the dataset's own set targets
it (`sh:targetClass`), whatever the shape is called. It keeps what the generated shape found in
the data, such as its geometry and value lists. The other classes stay in the data: SPARQL and
the describe pages still have them. Here the pack's stations stay and the sections go:

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/$/datasets/ds/generated-shapes?generatedShapes=false'
echo
curl -s 'http://localhost:7878/ds/ogc/collections' | grep -o '"id":"\(Station\|Section\)"' | sort -u
curl -s -X POST 'http://localhost:7878/$/datasets/ds/generated-shapes?generatedShapes=true' > /dev/null
```

<!-- test: output -->
```text
{"dataset":"ds","generatedShapes":false}
"id":"Station"
```

`generatedShapes=true` shows every class again at the next request. A new dataset takes
`generatedShapes=false` when it is created, and `GET /$/datasets/{name}` says which it shows.
The setting is kept in the dataset's shapes folder, so a store backup (`kind=store`) and its
restore carry it, as they carry the dataset's own shapes.

Shapes can also describe more classes than the data has features of. So that a GIS lists only
layers with something on them, leave the empty collections out of the OGC API's list:

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/$/datasets/ds/empty-collections?emptyCollections=false'
echo
curl -s -X POST 'http://localhost:7878/$/datasets/ds/empty-collections?emptyCollections=true'
```

<!-- test: output -->
```text
{"dataset":"ds","emptyCollections":false}
{"dataset":"ds","emptyCollections":true}
```

A collection is listed again after a write that gives it a feature, and its own address keeps
answering meanwhile. `emptyCollections=true`, the default, lists them all. The setting is kept
as `generatedShapes` is.

A pack usually lives in a git repository, released with tags. Give the repository and the tag
instead of the files: the pack is named after the repository and versioned by the tag (or
give `name` and `version`). Here the repository is a local folder; an `https://` URL works
the same way, with a `tokenFile` for a private one. With [access control](12-access-control.md),
installing from git is for server admins (the group `tripletrail:admin`), as it reads files and
URLs of the server; a dataset's admins install a pack by its files. Version 2.0 draws stations
in black:

<!-- test: file rail-pack/Station.ttl -->
```turtle
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .

<https://example.org/pack/rail#Station> a sh:NodeShape ;
  sh:targetClass <https://example.org/rail#Station> ;
  tts:refines true ;
  tts:color "#000000" .
```

<!-- test: run -->
```sh
git init -q rail-pack
git -C rail-pack add Station.ttl
git -C rail-pack -c user.name=me -c user.email=me@example.org commit -qm 'Rail pack'
git -C rail-pack tag v2.0
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/pack' \
  -d "{\"git\": {\"url\": \"file://$PWD/rail-pack\", \"tag\": \"v2.0\"}}"
```

<!-- test: output -->
```text
{"files":1,"name":"rail-pack","replaced":"rail@1.1","version":"v2.0"}
```

### The Shapes page

The **Shapes** page (`/$/ui/shapes/ds`) is where a dataset's shapes are looked through and
changed without writing Turtle. On the left a tree groups the node shapes by area: their group
(`sh:group` or `tts:group`), a file of the dataset's own set that holds several shapes, the
rest of the own set, the shapes held in the data, the pack, and the shapes generated from the
data. Each shape is marked with where it comes from (`own`, `data`, `pack`) and `overrides` when an own shape replaces a lower one
(`refines` when it only changes it). The search box above the tree finds shapes by name, class
or property, and opens the areas with a match. The arrow keys move through the tree: Right
opens an area or a shape's property shapes, Left closes it, Enter opens what is picked. On a
phone a list to pick from takes the tree's place.

A shape goes by its label or name, else by the last part of its IRI with the class it targets
next to it (`PersonShape · Person`), so several shapes of one class can be told apart. One that is
switched off says *deactivated*. Shapes written inside another one, such as the members of
`sh:or`, are in the Turtle of the shape that holds them.

A line at the top says whether the classes without a shape are shown, and how many there are:
"Classes without a shape: shown (12)", or "not shown (12 in the data)" for a dataset that shows
only the classes with shapes. Its button switches it (`generatedShapes`, above). While they are
not shown, the Map, Search and Records pages say so when they have nothing to list, with a link
back here. Describe pages and SPARQL still have every class.

A shape opens on tabs:

- **Overview**: its description, the classes it targets (each a link to their records), how
  many instances there are, its key, where it comes from, the readers that read it, its
  profiles and its map colour.
- **Properties**: its settings and its property shapes, seen by all readers or by one, described
  below.
- **Diagram**: the shape with its properties and the shapes it links to.
- **Turtle**: the shape as saved, or, while there are unsaved changes, the files a save would
  write.
- **Used by**: the readers that read it and those that don't, its layer and profiles, the other
  shapes that link to it (pick one to open it), and the pages that show its data.

The tab stays while you pick other shapes, so one tab can be read for shape after shape. Every
tab follows the bar at the top: the draft, or the saved version. `?shape=` with a shape's IRI
opens that shape, `?tab=` a tab (`overview`, `properties`, `diagram`, `turtle`, `usedby`), and
`?class=` with a class IRI the shape that targets it (the dataset's own first).

**Table**, beside **Browse** at the top, shows every node shape in one table instead
(`?mode=table`), to change many at once. **View for** picks a reader (`?reader=map`…): its
columns are the settings that reader reads, such as the map colour, the zoom it shows from and
the draw order for the map, and **Reads it** switches the reader on or off for a shape (as
**Hidden from** does). **All readers** shows the name, key, readers, profiles and whether the
shape is deactivated. Each column sorts (click its name) and has a filter. The keys work as in
the Records grid: the arrows move between cells, Enter or F2 edits a cell, Enter keeps the new
value and Esc puts the old one back. A changed cell is marked with a dot and tinted; every change
goes into the same draft, and the one bar under the table saves them all.

Picking a property shape in the tree opens **Properties** at its settings. One shape is read by
many readers (validation, the map, describe pages, search, the OGC API, the REST API, GraphQL,
the AI assistant and the record forms), so the tab has a **Seen by** switch:

- **All readers**, where it opens: a table with a row per property shape and a column per
  reader. Each cell says how that reader uses the property (a facet on the map, the group on
  describe pages, the field name in the APIs, the severity in validation) or "–" when it leaves
  it out. The table scrolls in its own box, keeps its headers in sight and is worked with the
  arrow keys. Pick a cell to open the property in the inspector with that reader's part open,
  or a reader's name to see that reader alone.
- **One reader**: its settings of the node shape (the map's colour and zoom, search's
  Searchable, the APIs' key), a table of that reader's settings per property with a **Read** box
  (untick it to hide the property from that reader) and **Also read by**, the property's other
  readers, and a preview of one record as that reader shows it with the unsaved changes: the
  map popup, the describe page, a search hit, the record form, what validation checks or what the
  assistant reads. A geometry is named by its kind ("a line", "a point"), as the map draws it,
  and another nested value as "a nested value". For the REST API, OGC API and GraphQL it is a sketch: the fields that API
  gives and the record's values as text, not the API's exact answer (its types, lists and ids
  differ); open the API to see that. **Open ↗** opens the real page
  with the draft where there is one. The link keeps the reader (`?lens=map`).

The inspector beside the table keeps **the data**, read by every reader (name, description,
order, key, Deactivated and the constraints) apart from a part per reader with its own
settings and its **Read by** box; it says which readers a change to the data part reaches.
Every change goes into the draft. The settings:

- **Name** (per language, chosen above the table), **Order**, **Group** and **Key**; on the
  map, **Facet**, **Colour by order**, **Colour classes** and **Time**.
- **Hidden** (describe pages leave the row out), **Hidden from** (the readers that leave the
  property out: map, describe, search, the REST API…) and **Deactivated**. A subclass's shape
  inherits the property for the readers it is not hidden from.
- The shape's own name and key, the readers it is hidden from or only for (a shape hidden from
  the map is no layer of its own, but its properties still reach its subclasses' layers, so an
  abstract *Asset* shape can carry the owner facet of signals and switches), and its
  **Profiles**: the use cases it belongs to. A name typed under **New profile** makes one and puts the shape in
  it. A shape in no profile is in all of them, and the box above the list shows only the
  shapes of one profile.

The page's link names the shape and the tab shown (`?shape=IRI&tab=…`), so **Share** in the
top bar copies a link that opens the same view.

**Diagram** draws the shape with its properties, the shapes they link to (by `sh:class`) on
the right and the shapes that link to it on the left; pick one to show it.

The **Turtle** tab reads one shape from `…/shapes?shape=` with the shape's IRI: the node shape
and its property shapes (`reader=` and `profile=` apply as for all the shapes). The pack's
station shape:

<!-- test: run -->
```sh
curl -s -H 'Accept: text/turtle' \
  'http://localhost:7878/$/datasets/ds/shapes?shape=https://example.org/pack/rail%23Station' \
  | grep -c 'sh:NodeShape'
```

<!-- test: output -->
```text
1
```

**All settings…** beside the shape's settings, or a property's name in the table, opens a form
with everything the page can change: also descriptions, the map colour, the zoom it shows
from and its draw order, and a property's viewer, facet and time. The forms are built from
editor shapes the server ships, which the page reads from `…/shapes/form`:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/datasets/ds/shapes/form' | grep -o '"label":"Map colour"'
```

<!-- test: output -->
```text
"label":"Map colour"
```

The node shape's form also sets how new records are named and where the class shows up.
**IRI template** is the IRI a record gets when it is made without one, on the Records page, with
the REST API or from QGIS: `{code}` is the new record's value of the key `code`, and `{uuid}` a
random UUID. Type `https://example.org/station/{code}` there and save, and a station added with
code `HAL` is `https://example.org/station/HAL`. A placeholder that is no key of the shape is
refused next to the field, with the keys you can use, and nothing is saved. **Label from** picks
the property whose value labels an instance, and **Valid from and until** the properties that
hold the first and last day it is valid, which valid-at queries and the OGC API's `datetime`
read; either may stay empty for an open side. Both list the shape's own properties, and both
sides must be among them. A path written in the
Turtle as a sequence or inverse path is shown read-only, and editing the other side keeps it. **Searchable**
unticked keeps the class out of search, and **Merge small features below zoom** sets the zoom
below which the map counts features smaller than a pixel instead of sending each. A property's
form has **Colour by order**, where the map's **Colour by** lists the facet, **Colour
classes**, the classes a map colours a range facet's values in (**+ Class** adds one before the
last, which takes every higher value; each has its upper bound and a label), and **Ordered
periods**, which makes validation report a period that ends before it begins.

The page sends what you type to the shapes API, which checks the template the same way:

<!-- test: file template.json -->
```json
{"changes": [{"shape": "https://example.org/pack/rail#Station",
              "setting": "iriTemplate", "value": "https://example.org/station/{nope}"}]}
```

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/$/datasets/ds/shapes/edit?dry=true' \
  -H 'Content-Type: application/json' --data-binary @template.json | grep -o '{nope} is no key[^:]*'
sed -i 's/{nope}/{code}/' template.json
curl -s -X POST 'http://localhost:7878/$/datasets/ds/shapes/edit?dry=true' \
  -H 'Content-Type: application/json' --data-binary @template.json | grep -o 'iriTemplate[^h]*https://example.org/station/{code}' | grep -o 'https.*'
```

<!-- test: output -->
```text
{nope} is no key of the shape
https://example.org/station/{code}
```

**Changes**, the third page beside **Browse** and **Table** (`?mode=changes`, with the number
of unsaved changes on it), reviews the draft before it takes effect. It lists what the draft
changes, one row per setting, constraint, group, profile or setting of the set: **Added**,
**Changed** or **Removed**, the item (*Section › maxSpeed*), what (*Facet*), the saved value
struck through and the new one. A change that puts the saved value back is no row. Pick an item
to open the shape at that setting on Browse. Under the list, **Map**, **Describe page**,
**Search** and **REST API** open those pages in a new tab drawn with the draft. Beside it are
**Validation** and **Make it live**: **Save**, **Propose as a pull request…** (TripleTrail
Enterprise, when the shapes come from git), **Export Turtle** and **Discard the draft**. A save
the server refuses opens Browse at the field it is about, with the reason next to it. A **Note**
typed above **Save** goes with the change into the [shapes history](#see-what-changed-in-the-shapes).

Under the previews, **Saved changes** lists what was saved before, newest first, twenty at a time
(**Show older changes** for more): when, who, what (*Edited on this page, version 4*, a file
saved, a rollback, a pull from git, a pack installed), the note, and each field that changed
with its old value struck through and the new one. A shape added or removed whole shows its
Turtle. Pick a shape there to open its **History** tab on Browse (`?tab=history`), which lists
the saved changes to that shape and its property shapes only.

**Diagram**, the fourth page (`?mode=diagram`), draws every node shape of the dataset as a box,
like a UML class diagram: its name, its layer, its attributes (`maxSpeed : integer [1]`) and the
arrows to the shapes its values point to (`sh:node`, or the class of another shape), named after
the property and its multiplicity (`1`, `0..1`, `1..*`). Open arrows point to a superclass's
shape. It follows the draft, so a shape you renamed has its new name. **What the diagram shows**
picks the layers (own set, pack, generated), the areas of the contents tree, whether the
attributes are listed, and whether only shapes with instances are drawn. Drag a box to move it,
or pick it (click, or Enter) and move it with the arrow keys; the browser keeps the positions per
dataset, and **Auto layout** forgets them. A picked box lists its links in and out, with
**Open the shape's page**. **Fit**, **+** and **−** zoom; **SVG** and **PNG** download the
drawing, and **Mermaid** shows it as a Mermaid class diagram to paste in a README or a wiki.

The diagram also changes the shapes, in the draft like every other page. Drag **+ Node shape**
from the toolbar onto the diagram (or click it) and give the class it describes: the node shape
is named after the class with *Shape* added, unless you give its IRI. Drag **+ Property** onto a
box (or pick the box and click **Add a property**) and give the property's IRI and its values: a
kind of value (text, a whole number, a date…) or a link to another node shape. To link two
shapes, drag from the dot on a box's right edge to the other box, or pick the box and click
**Link to…**. The box picked shows its name, which you can change, and its properties: click one
to edit it in the same panel as on the Properties tab (how many values, the readers…), or
**✕** to delete it. **Delete** deletes the node shape; shapes generated from the data, from the
pack, or refining one of those can't be deleted (hide them from the readers on their page
instead). Each change shows on Changes as **Added** or **Removed**, with **Undo**, **Save** and
the rest under the diagram. Box positions are kept in this browser, per dataset and per
signed-in user.

The server gives the same diagram, of the saved shapes, as Mermaid text (or as JSON with
`format=json`, the default; `layer=` keeps some layers, as a comma list):

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/datasets/ds/shapes/diagram?format=mermaid'
```

<!-- test: output contains -->
```text
  Section --> "1" Station : from
  Section --> "1" Station : to
```

**Validate before and after**, on Changes, validates the data with the shapes as they are and as your unsaved
changes would make them, and saves nothing. It says how many results are new and how many are
gone, by shape, then lists the first of them, each focus node linked to its describe page; "No
new or gone results" when the changes report nothing more or less. The results use the page's
own words: a shape is named as in the list (*Section › maxSpeed* for a property), a constraint
as the Constraints block names it (*Minimum*), and a value as plain text (`50`), with the IRI
or the literal as written in its tooltip. **Only** followed by the shape picked on Browse
does the same for that shape alone, and with no unsaved change it lists the results the
shape gives now. **Data to validate** chooses the graphs (none ticked: the default graph) and
whether the inferred triples the dataset keeps are included. A run shows **Cancel** while it
works, and one that reaches the query time limit, or more data than the memory limit lets the
server copy, says so. The results take the focus, so screen readers read them out.

While there are unsaved changes, the bar with **Undo**, **Redo**, **Save**, **Review the
changes** (it opens Changes) and **Discard** stays at the foot of Browse, Table and Diagram, so you can save from anywhere on a long page
(on a phone it is one row that scrolls sideways). **Discard** is off when there is nothing to
discard. On a narrow screen the property table scrolls sideways in its own box.

**Undo** and **Redo** (or Ctrl+Z and Ctrl+Shift+Z, ⌘ on a Mac) step back and forth through the
changes not saved yet: settings, constraints, groups and new profiles, in the order you made them.
While you type in a text box, Ctrl+Z undoes your typing there, as usual. Saving, discarding or
reloading the page starts a new history.

Your unsaved changes are one **draft** for the whole dataset: they stay when you pick another
shape, and the browser keeps them, per dataset and per signed-in user, when you reload the page
or come back later. A reload or a closed tab with a draft asks first. The bar above the shapes
says **Showing: draft** and how many changes are unsaved; **Saved version** shows the shapes as
saved, read-only, with the draft kept aside, and **Draft** brings it back. When the shapes
were saved again since the draft was started, the bar says so. **Save** and **Discard** empty
the draft. It lives in this browser only: another browser or another person doesn't see it.

On Changes, **Export Turtle** shows the files a save would write, each with a download,
**Map** opens the Map page in a new tab drawn with the unsaved changes (for an hour, saving
nothing), **Describe page** does the same for the page of one instance of the shape picked on
Browse, **Search** and **REST API** for the Search page and the API's docs page, and **Save** keeps them as
the next version of the dataset's own set (changes of a shape in the data go to
[its graph](#shapes-that-come-with-the-data) instead, unless you chose the own set). A shape that is generated or from the pack gets a file
of its own that refines it (`tts:refines true`): it holds only what you changed, so the rest of
the shape, and properties the data gains later, still come from below. Every save is checked first, and
**Versions** lists the kept versions, each with a rollback. The Turtle of an own file can be
edited on the page as well, checked as you type. When the shapes come from a git repository,
the page saves nothing: change the repository, or download the changed files with **Export
Turtle**. With TripleTrail Enterprise, the changes can instead be proposed with **Propose as a pull request…**,
which asks for a title and a description and can first show what the changes do: the server commits
them on a new branch of the repository and opens a pull request (a merge request on GitLab),
whose review decides, and the merge goes live through the push webhook. The pull request
says what each reader (the map, describe pages, search, the APIs, validation) and each
profile would read differently, and the server validates all of the data with the proposed
shapes and comments on the pull request with how many results are new or gone, by shape
(the results themselves, which are data, only when the binding allows it)
(`POST …/shapes/proposals`, see [the reference](../server.md#proposed-shape-changes-tripletrail-enterprise)).
**Proposals** lists what was proposed, with a link to each pull request, whether it is still
open, merged or closed (asked of the repository when the list opens), and how its validation went.
Proposing is for the dataset's admins and for the people or groups named in its
`shapeEditors` in the access configuration, so modellers can propose without being able to
change the server, and the pull request's reviewers approve.

The Diagram's node shapes and property shapes are made the same way, with `shapes` and
`properties` beside `changes` (here with `dry=true`, which saves nothing and answers the files
that would change):

<!-- test: file model.json -->
```json
{"shapes": [{"iri": "https://example.org/rail#SignalShape",
             "targetClass": "https://example.org/rail#Signal", "name": "Signal"}],
 "properties": [{"shape": "https://example.org/rail#SignalShape",
                 "path": "https://example.org/rail#aspect",
                 "datatype": "http://www.w3.org/2001/XMLSchema#string"}]}
```

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/$/datasets/ds/shapes/edit?dry=true' \
  -H 'Content-Type: application/json' --data @model.json | jq -c '.changed'
```

<!-- test: output -->
```text
["SignalShape.ttl"]
```

The page saves through the shapes API, which a script can call too. This renames the pack's
stations in English:

<!-- test: file edit.json -->
```json
{"changes": [{"shape": "https://example.org/pack/rail#Station", "setting": "name",
              "value": "Railway station", "lang": "en"}],
 "note": "The name riders know"}
```

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/$/datasets/ds/shapes/edit' \
  -H 'Content-Type: application/json' --data-binary @edit.json
echo
curl -s -D - -o /dev/null 'http://localhost:7878/$/datasets/ds/shapes' | grep -i '^tripletrail-shapes'
```

<!-- test: output -->
```text
{"changed":["Station.ttl"],"version":1}
TripleTrail-Shapes: pack rail-pack@v2.0; local; version=1
```

The file it wrote holds the new name and `tts:refines`, and nothing else of the pack's shape:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/datasets/ds/shapes/files/Station.ttl' | grep -c 'refines\|Railway station'
```

<!-- test: output -->
```text
2
```

A profile is made in the same request that puts a shape in it. Readers then take `profile=`
to read only that use case's shapes (and those in no profile). Putting a shape in a profile only
chooses where it shows: a shape file that says no more than `tts:inProfile` about a class keeps
the class's geometry and properties. So does one that only says something about the class, such
as its `tts:labelPath` or `tts:color`, and lists no properties itself. A `tts:labelPath` also
holds for the subclasses, so one shape for the top class of a model is enough to show every
record by its name instead of its IRI; a subclass with a label path of its own keeps that one.

<!-- test: file profile.json -->
```json
{"profiles": [{"iri": "urn:tripletrail:profile:maintenance", "label": "Maintenance"}],
 "changes": [{"shape": "https://example.org/pack/rail#Station", "setting": "profiles",
              "value": ["urn:tripletrail:profile:maintenance"]}]}
```

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/$/datasets/ds/shapes/edit' \
  -H 'Content-Type: application/json' --data-binary @profile.json
echo
curl -s 'http://localhost:7878/$/datasets/ds/shapes/outline' | grep -o '"profiles":\[{[^]]*\]'
```

<!-- test: output -->
```text
{"changed":["Station.ttl","profiles.ttl"],"version":2}
"profiles":[{"iri":"urn:tripletrail:profile:maintenance","label":"Maintenance","shapes":1}]
```

The Search endpoints, the describe pages and the map's tiles take the same `profile=` (their
links to other describe pages keep it), and so do the Map and Explore pages in their links:
`/$/ui/map/ds?profile=urn:tripletrail:profile:maintenance` draws only that profile's layers and
those in none. Here both classes stay, since the sections are in no profile and so in
every one; a profile the shapes do not know is refused:

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' 'http://localhost:7878/ds/search/classes?profile=urn:tripletrail:profile:maintenance'
curl -s 'http://localhost:7878/ds/search/classes?profile=urn:tripletrail:profile:planning'
echo
```

<!-- test: output -->
```text
200
Unknown profile <urn:tripletrail:profile:planning>
```

The same request changes what validation checks: a change names a SHACL Core `constraint` in
place of a `setting`. On a property shape (`path`), every constraint of SHACL Core:
`minCount`, `datatype`, `pattern`, `in` and the rest; on a node shape and a property shape
`severity` and `message`; on a node shape `closed` and `ignoredProperties`. Lists are JSON
arrays, and `null` removes a constraint. This checks that station codes are three capitals,
and makes a code that is not a warning, with a message of its own:

<!-- test: file code.json -->
```json
{"changes": [
  {"shape": "https://example.org/pack/rail#Station", "path": "https://example.org/rail#code",
   "constraint": "pattern", "value": "^[A-Z]{3}$"},
  {"shape": "https://example.org/pack/rail#Station", "path": "https://example.org/rail#code",
   "constraint": "severity", "value": "Warning"},
  {"shape": "https://example.org/pack/rail#Station", "path": "https://example.org/rail#code",
   "constraint": "message", "value": "A station code is three capitals", "lang": "en"}]}
```

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/$/datasets/ds/shapes/edit' \
  -H 'Content-Type: application/json' --data-binary @code.json
echo
curl -s 'http://localhost:7878/$/datasets/ds/shapes/outline' | grep -o '"pattern":"[^"]*","severity":"Warning"'
```

<!-- test: output -->
```text
{"changed":["Station.ttl"],"version":3}
"pattern":"^[A-Z]{3}$","severity":"Warning"
```

The outline gives each shape's and property's `constraints` in the same form (here also the
`minCount`, `maxCount` and `datatype` the generated shape found), and an invalid value (a
negative count, a pattern that is no regular expression, a minimum or maximum that is no value
of the property's datatype, such as `"abc"` for a speed in `xsd:integer`) answers `400` naming
the constraint, and nothing is saved. A good minimum or maximum is written in the property's
datatype (`"200"` becomes `200`, an `xsd:integer`), so that it compares with the values. On the
Shapes page, such a value typed in **Minimum**, **Above**, **Maximum** or **Below** shows the
message under the box and stays out of the unsaved changes.
As with settings, the own file holds the station shape's changed property only, copied whole
from below, so the constraints the pack or the generated shape give it stay, and so do the
other properties'. One exception: the value list and the counts a generated shape found in the
data (`sh:in`, `minCount`, `maxCount`) are a profile, not rules: they follow the data as it
changes. (The type it found, `datatype`, `class` or `nodeKind`, is copied and checked: it is
what the page shows as the property's type.) A change to a property only the generated shape has leaves them out of the own file,
unless the change sets one of them, and the readers still take them from the generated shape
(a key with one value stays one value in the REST API). The outline names them in the
property's `profiled`.

Before you keep a change to what validation checks, see what it would find. `dry=true` with
`validate=true` validates the data with the shapes as they are and as the change would make
them, saves nothing, and answers how many results are `new` and `gone`, by shape
(`newByShape`, `goneByShape`), with the first of them (`newResults`, `goneResults`), each with the
messages of its shape. Two
stations, Leuven and Liège, have two-letter codes, which the pattern above reports. This asks
what allowing two or three capitals would change:

<!-- test: file two-or-three.json -->
```json
{"changes": [{"shape": "https://example.org/pack/rail#Station", "path": "https://example.org/rail#code",
              "constraint": "pattern", "value": "^[A-Z]{2,3}$"}]}
```

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/$/datasets/ds/shapes/edit?dry=true&validate=true' \
  -H 'Content-Type: application/json' --data-binary @two-or-three.json \
  | grep -o '"new":[0-9]*\|"gone":[0-9]*\|"focus":"[^"]*"'
curl -s -D - -o /dev/null 'http://localhost:7878/$/datasets/ds/shapes' | grep -i '^tripletrail-shapes'
```

<!-- test: output -->
```text
"gone":2
"focus":"https://example.org/rail#LG"
"focus":"https://example.org/rail#LV"
"new":0
TripleTrail-Shapes: pack rail-pack@v2.0; local; version=3
```

The two warnings would go and none would come, and the set is still at version 3: nothing was
saved. `shape=` validates one node shape, `graph=` (repeatable, `default` for the default graph)
chooses the data, and `inferred=true` adds the dataset's kept RDFS or OWL entailment, so a
shape that targets a class also checks its subclasses' instances. The preview stops at the
query time limit, and only one runs at a time on a dataset. Several graphs together are
validated in a copy, whose copied quads must fit a quarter of the dataset's memory limit
(`maxMemory`, or the server's `--memory-limit`); a single graph is validated where it is, and
the default graph is shared rather than copied.

On the page, the form of a property (its name in the table) and of the node shape (**All
settings…**) end in a **Constraints** block: the constraints the shape has, each with a line on
what it checks and **Remove**, and a **+ Constraint** menu that adds one. The menu, the fields
and their help come from the same editor shapes (`propertyConstraints` and `nodeConstraints` in
`…/shapes/form`), so the page knows every constraint the API takes. **Datatype** is a pick list
of the XSD and GeoSPARQL literal types, each with a line on what it holds (`geo:wktLiteral` is a
geometry in Well-Known Text), and takes another datatype's IRI too. A value the server refuses
is shown next to its field, with the server's words, and nothing is saved. Every control has a
label and works from the keyboard, and after a save the focus stays on the field you edited.
A constraint the generated shape only found in the data is greyed out, with the note *Found in
the data*: it follows the data, has no **Remove**, and a save leaves it out of your own shapes
unless you change it. Writes to records are checked against what your shapes state, never
against what was only found in the data. A set customised before 0.5.0 holds copies of those
lists and counts, and a write of a value the data did not have then is flagged, as in *Line: “99”
is not one of: 25, 36, 50A.*: **Remove** them here, or customise again.

**Property groups**, under the table, are the groups readers file the properties under (the
sections of a describe page). Type a name under **New group** to make one, rename one in its
box, and move it up or down with the arrows; the table's **Group** column puts a property in
one. A group is a `sh:PropertyGroup` with an `rdfs:label` and an `sh:order`, and the same
request makes, renames and orders it (`groups`, with `label`, `lang` and `order`). A group of
the pack or of TripleTrail's own (`Attributes`, `Links`) is copied into an own file first, so
its other languages stay:

<!-- test: file groups.json -->
```json
{"groups": [{"iri": "https://example.org/rail#Group-Identity", "label": "Identity", "order": -1}],
 "changes": [{"shape": "https://example.org/pack/rail#Station", "path": "https://example.org/rail#code",
              "setting": "group", "value": "https://example.org/rail#Group-Identity"}]}
```

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/$/datasets/ds/shapes/edit' \
  -H 'Content-Type: application/json' --data-binary @groups.json
echo
curl -s 'http://localhost:7878/$/datasets/ds/shapes/outline' | grep -o '"groups":\[{"iri":"[^"]*","label":"[^"]*"'
```

<!-- test: output -->
```text
{"changed":["Station.ttl","groups.ttl"],"version":4}
"groups":[{"iri":"https://example.org/rail#Group-Identity","label":"Identity"
```

**Settings of the set**, under the groups, hold what applies to all the shapes of the
dataset's own set: **Take out of labels** (`tts:labelStrip`, a regular expression a line,
whose matches the map leaves out of its labels), **Most specific class only**
(`tts:mostSpecificOnly`: an instance is listed under its most specific class only), **Hide the
generated shapes from** (`tts:hidesGenerated`: the readers that show only the set's own
classes, a box for each, named as **Seen by** names them: Map, Search, OGC…) and **Quality report graphs** (`tts:qualityReport`, a graph IRI a line, each with a
stored validation report that the map shows as a data-quality facet). They are saved with the
other changes, on the set's node, and the edit request takes them as `"set": {...}`.

### Check a pack before you upgrade

Before installing a new release of a pack, ask what it would do: the same `PUT` with
`?dry=true` installs nothing and answers a report. Release 3.0 of the rail pack renames the
station shape to `Stop` and adds one for platforms:

<!-- test: file pack-3.json -->
```json
{"name": "rail-pack", "version": "v3.0",
 "files": {"Stop.ttl": "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . <https://example.org/pack/rail#Stop> a sh:NodeShape ; sh:targetClass <https://example.org/rail#Station> ; tts:color \"#000000\" .",
           "Platform.ttl": "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . <https://example.org/pack/rail#Platform> a sh:NodeShape ; sh:targetClass <https://example.org/rail#Platform> ; tts:color \"#9467bd\" ."}}
```

<!-- test: run -->
```sh
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/pack?dry=true' --data-binary @pack-3.json
```

<!-- test: output contains -->
```text
"added":["https://example.org/pack/rail#Platform","https://example.org/pack/rail#Stop"]
"noData":[{"class":"https://example.org/rail#Platform","shape":"https://example.org/pack/rail#Platform"}]
"orphaned":[]
"overrides":[{"how":"refines","packShape":"https://example.org/pack/rail#Stop","shape":"<https://example.org/pack/rail#Station>"}]
"removed":["https://example.org/pack/rail#Station"]
"replaces":"rail-pack@v2.0"
```

The dataset's `Station.ttl` refines the pack's station shape. It still meets the renamed
shape, by the stations' class, so `overrides` lists it on `Stop`: the stations keep the name
"Railway station". An override that would meet nothing any more is listed under `orphaned`
instead: after the upgrade it would stand alone. `noData` lists the release's shapes for
classes the data has no instances of: there are no platforms here.

The same check runs without a server, on the pack's folder, the release installed now and
the own set, with the data files. A release with platforms only would leave the station
override alone, and `--strict` then exits with status 1, which suits a CI job of the pack's
repository:

<!-- test: run -->
```sh
mkdir -p v4 own
echo '@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . <https://example.org/pack/rail#Platform> a sh:NodeShape ; sh:targetClass <https://example.org/rail#Platform> ; tts:color "#9467bd" .' > v4/Platform.ttl
curl -s 'http://localhost:7878/$/datasets/ds/shapes/files/Station.ttl' > own/Station.ttl
tripletrail shapes check --pack v4 --installed rail-pack --own own --data network.ttl --strict 2>/dev/null \
  || echo "exit $?"
```

<!-- test: output -->
```text
Shapes added: 1
  <https://example.org/pack/rail#Platform>
Shapes removed: 1
  <https://example.org/pack/rail#Station>
Shapes changed: 0
Own overrides kept: 0
Own overrides that would stand alone: 1
  <https://example.org/pack/rail#Station> on <https://example.org/pack/rail#Station> (refines)
Shapes for classes without instances: 1
  <https://example.org/pack/rail#Platform> (class <https://example.org/rail#Platform>)
exit 1
```

A server can also install a pack as it starts: `--pack DIR` puts the pack in that folder on
the first `--dataset` (or `--pack NAME=DIR` on another), unless that release is installed
already. The folder's `pack.json` names the release; without one, the pack takes the folder's
name and the version `local`:

<!-- test: run -->
```sh
echo '{"name": "rail-pack", "version": "v4.0"}' > v4/pack.json
```

<!-- test: serve -->
```sh
tripletrail serve --location db --dataset ds --pack v4
```

<!-- test: run -->
```sh
curl -s -D - -o /dev/null 'http://localhost:7878/$/datasets/ds/shapes' | grep -i '^tripletrail-shapes'
```

<!-- test: output -->
```text
TripleTrail-Shapes: pack rail-pack@v4.0; local; version=4
```

### See what changed in the shapes

Every change of a dataset's shapes is recorded: a save on the Shapes page, a file or set put
through the API, a rollback, a pull from git, and a pack installed or removed. Each record is a
PROV-O activity with who made it (the agent of the API key or sign-in), when, the note given
with it, the version it made from which, and each shape and field that changed, with the old
and the new value. The records are kept with the shapes, and `…/shapes/sparql` reads them as
the graph `urn:tripletrail:shapes:history`. The packs this chapter installed, oldest first:

<!-- test: file history.rq -->
```sparql
PREFIX prov: <http://www.w3.org/ns/prov#>
PREFIX tts: <http://w3id.org/tripletrail/shapes#>
SELECT ?made (COUNT(?change) AS ?changes) WHERE {
  GRAPH <urn:tripletrail:shapes:history> {
    ?a tts:changeKind "pack" ; tts:sequence ?n ; prov:generated ?made .
    OPTIONAL { ?change prov:wasGeneratedBy ?a }
  }
} GROUP BY ?made ?n ORDER BY ?n
```

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/datasets/ds/shapes/sparql' -H 'Accept: text/csv' \
  --data-urlencode query@history.rq
```

<!-- test: output -->
```text
made,changes
urn:tripletrail:shapes:pack:rail@1.0,1
urn:tripletrail:shapes:pack:rail@1.1,1
urn:tripletrail:shapes:pack:rail-pack@v2.0,2
urn:tripletrail:shapes:pack:rail-pack@v4.0,2
```

Release 4.0, installed by `--pack` as the server started, removed the station shape and added
the platform one: two changes. Each change is a `tts:ShapeChange` with `tts:change` (`added`,
`removed` or `changed`), `tts:shape` (or, for a property shape without an IRI, `tts:of` its node
shape and `tts:path`), and, for a field, `tts:field` with `tts:oldValue` and `tts:newValue`.

The same records come as JSON from `…/shapes/history`, newest first: `shape=` keeps those that
changed one shape (or its property shapes), `limit=` (50 unless given, at most 500) and
`before=` page through them. The last change of the rail-pack's platform shape:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/datasets/ds/shapes/history?limit=1&shape=https%3A%2F%2Fexample.org%2Fpack%2Frail%23Platform' \
  | grep -o '"kind":"[a-z]*"\|"pack":"[^"]*"\|"change":"[a-z]*"'
```

<!-- test: output -->
```text
"kind":"pack"
"pack":"rail-pack@v4.0"
"change":"added"
```

The note given with the first edit of the station shape in [The Shapes page](#the-shapes-page)
stays with that edit:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/datasets/ds/shapes/history?shape=https%3A%2F%2Fexample.org%2Fpack%2Frail%23Station' \
  | grep -o '"kind":"[a-z]*","note":"[^"]*"'
```

<!-- test: output -->
```text
"kind":"edit","note":"The name riders know"
```

### Draw a line between two features

Some features have no geometry of their own, only links to features that have one: a section
of line runs from one station to another. A geometry way with `tts:lineBetween` draws them as
the straight line between the two linked geometries. Two stations and a connection between them:

<!-- test: file connection.ttl -->
```turtle
@prefix rail: <https://example.org/rail#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

rail:north a rail:Station ; geo:hasGeometry [ geo:asWKT "POINT(4.36 50.86)"^^geo:wktLiteral ] .
rail:south a rail:Station ; geo:hasGeometry [ geo:asWKT "POINT(4.34 50.83)"^^geo:wktLiteral ] .
rail:c1 a rail:Connection ; rail:from rail:north ; rail:to rail:south .
```

The connection's shape tries its own geometry first, then the line from `rail:from` to
`rail:to`:

<!-- test: file Connection.ttl -->
```turtle
@prefix rail: <https://example.org/rail#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .

rail:ConnectionShape a sh:NodeShape ;
  sh:targetClass rail:Connection ;
  tts:key "connection" ;
  tts:geometry [ sh:order 0 ; sh:path ( geo:hasGeometry geo:asWKT ) ] ,
    [ sh:order 1 ;
      tts:lineBetween ( ( rail:from geo:hasGeometry geo:asWKT )
                        ( rail:to geo:hasGeometry geo:asWKT ) ) ] .
```

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/ds/data' -H 'Content-Type: text/turtle' --data-binary @connection.ttl -o /dev/null
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/files/Connection.ttl' --data-binary @Connection.ttl -o /dev/null
curl -s 'http://localhost:7878/ds/ogc/collections/connection/items?f=json' | grep -o '"geometry":{[^}]*}'
```

<!-- test: output -->
```text
"geometry":{"coordinates":[[4.36,50.86],[4.34,50.83]],"type":"LineString"}
```

The map, the vector tiles, the REST API and search draw and filter the connection by that line. A
connection with a geometry of its own keeps it.

### Name views of the map

A map view (`tts:MapView`) is a named lens on the map, picked from the **View** list above its
layers: the classes it shows (the other layers are hidden), the filters it sets, the facet it
colours by and the facets its filter panel lists first. Readers who don't know the data start from a view instead of an empty set of
filters. The fast sections, coloured by their speed:

<!-- test: file views.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .

ex:fastLines a tts:MapView ;
  tts:key "fast" ;
  rdfs:label "Fast lines" ;
  rdfs:comment "Sections where trains run at 160 km/h or more." ;
  sh:order 1 ;
  tts:showsClass ex:Section ;
  tts:filter [ tts:key "maxSpeed" ; sh:in ( 160 300 ) ] ;
  tts:colorFacet "maxSpeed" ;
  tts:listsFacets ( "maxSpeed" "electrified" ) .
```

A filter names a facet by its key, with `sh:in ( … )` for the values kept or, on a range
facet, `sh:minInclusive` and `sh:maxInclusive`. `tts:listsFacets` names the facets the
filter panel shows at the top, in that order, also on a layer the view hides once you show it.
A filter, colour or listed facet naming a facet the class doesn't have is left out for that
class. The map reads its views from its style:

<!-- test: run -->
```sh
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/files/views.ttl' --data-binary @views.ttl -o /dev/null
curl -s 'http://localhost:7878/ds/tiles/style.json' \
  | grep -o -e '"colors":{[^}]*}' -e '"facets":{[^}]*}' -e '"filters":{"Section":{[^}]*}' \
    -e '"key":"fast","title":"[^"]*"'
```

<!-- test: output -->
```text
"colors":{"Section":"maxSpeed"}
"facets":{"Section":["maxSpeed","electrified"]}
"filters":{"Section":{"maxSpeed":["160","300"]}
"key":"fast","title":"Fast lines"
```

Picking the view puts its layers, filters and colours in the page's link with `view=fast`, so
the link can be shared like any other; changing a filter afterwards keeps the view's name. A
view shows only the layers a reader may see, and one that shows none of them is not listed.
`sh:deactivated true` switches a view off.

### Compute a facet from the data

A facet can take its value from a SPARQL pattern instead of a path (`tts:select`): a value
the data doesn't hold but implies, such as whether a section meets a requirement. The pattern
binds `?value` for the feature `$this`, written with full IRIs; its other variables stay inside
it. The sections, as fast or slow:

<!-- test: file speed.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .

ex:SectionSpeedShape a sh:NodeShape ;
  sh:targetClass ex:Section ;
  tts:key "Section" ;
  tts:geometry [ sh:order 0 ; sh:path ( geo:hasGeometry geo:asWKT ) ] ;
  sh:property [
    sh:path ex:maxSpeed ;
    tts:key "speedClass" ;
    sh:name "Speed class" ;
    tts:facet tts:Facet-Values ;
    tts:onlyFor tts:Reader-Map ;
    tts:select """
      OPTIONAL { $this <https://example.org/rail#maxSpeed> ?speed }
      BIND(IF(!BOUND(?speed), "unknown", IF(?speed >= 160, "fast", "slow")) AS ?value)
    """
  ] .
```

<!-- test: run -->
```sh
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/files/speed.ttl' --data-binary @speed.ttl -o /dev/null
curl -s 'http://localhost:7878/ds/tiles/facets/Section' | grep -o '"key":"speedClass"[^]]*]'
```

<!-- test: output -->
```text
"key":"speedClass","more":false,"title":"Speed class","values":[{"count":7,"label":null,"value":"fast"},{"count":5,"label":null,"value":"slow"}]
```

The map counts it, filters on it and colours by it like any other facet. The pattern runs
when the map asks, for each feature it draws or counts, so keep it to the feature and its
neighbours. Its count gets at most 10 seconds: a computed facet that fails (too slow for the
data) comes without values while the others still show; after a timeout it is not counted
again until the server's indexes for the map are ready, which it makes after a start or a change and
which hold the facet's values, or until the data or the shapes change. It is no property of the features in the OGC API, REST or
GraphQL: `tts:onlyFor tts:Reader-Map` keeps the other readers from the path it names.

The pattern is checked when the shapes are saved: it must parse, bind `?value`
and call no `SERVICE` but TripleTrail's own (a map must not wait on another endpoint). A pattern
that binds no `?value` is refused:

<!-- test: run -->
```sh
sed -e 's/ AS ?value)/ AS ?class)/' -e 's/SectionSpeedShape/WrongShape/' \
  -e 's/"Section"/"Wrong"/' speed.ttl > wrong.ttl
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/files/wrong.ttl' --data-binary @wrong.ttl
```

<!-- test: output -->
```text
The shapes are not valid:
<https://example.org/rail#WrongShape>: the facet "speedClass"'s tts:select binds no ?value
```

### Keep a property from the record forms

The forms that show and edit one record read the shapes as a reader of their own,
`tts:Reader-Forms` (`forms`), so `tts:hiddenFrom` and `tts:onlyFor` work on them as on the map
or describe pages. The speed class above is only for the map, so the forms leave it out, and a
property hidden from the forms stays on the map:

<!-- test: run -->
```sh
for reader in map forms; do
  curl -s "http://localhost:7878/\$/datasets/ds/shapes?reader=$reader" | grep speedClass > /dev/null \
    && echo "$reader: speed class" || echo "$reader: no speed class"
done
```

<!-- test: output -->
```text
map: speed class
forms: no speed class
```

The forms draw each field with the editor its shape names (`dash:editor`, such as
`dash:TextAreaEditor` or `dash:EnumSelectEditor`), or the one that fits its values: a check
box for a boolean, a list for `sh:in`, a date picker for a date. A list shows resources by
their names. It has the values that your own shapes allow, not those the generated shapes found
in the data. A record whose value is not in the list keeps it, marked *(not in the list)*, until
you choose another. **none** empties the property, and **Another value…** gives a box for a value
outside the list, which is saved and flagged like any other that breaks the shapes. The REST
API's OpenAPI definition has the same values as `enum`. The web UI's pages share one
renderer for this, the ES module `/$/ui/core/forms.js` (before v0.6.0, `/$/ui/forms.js`); see
[the reference](../server.md#shapes).

### Add your own SHACL rules

Shapes you already have, plain SHACL without a `tts:` annotation (like the one in
[chapter 6](06-validation-and-reasoning.md)), can be the dataset's own shapes as they are. Such
a constraint shape is no class of its own: its rules join the shape of the class it targets, or
of each of them when it targets several. A `sh:name` in it names the property in Records, Search
and the map too, in the reader's language when it has several. The names of the properties in
records, the REST API and GraphQL stay as they were: a rule changes none of them.
This one says every section must say whether it is electrified:

<!-- test: file rules.ttl -->
```turtle
@prefix ex:  <https://example.org/rail#> .
@prefix sh:  <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ex:SectionRules a sh:NodeShape ;
  sh:targetClass ex:Section ;
  sh:property [ sh:path ex:electrified ; sh:datatype xsd:boolean ; sh:minCount 1 ] .
```

The REST API still has one `Section`, and a change that leaves `electrified` out is flagged (a
dry run here, which writes nothing):

<!-- test: run -->
```sh
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/files/rules.ttl' --data-binary @rules.ttl -o /dev/null
curl -s 'http://localhost:7878/ds/search/classes' | grep -io '"id":"section"'
curl -s -X PATCH 'http://localhost:7878/ds/api/v1/Section/https%3A%2F%2Fexample.org%2Frail%23S01?dry=true' \
  -H 'Content-Type: application/json' -d '{"electrified": null}' | grep -o '"key":"electrified","message":"[^"]*"'
```

<!-- test: output -->
```text
"id":"Section"
"key":"electrified","message":"electrified is missing."
```

### Show data quality on the map

A SHACL validation report of the data ([chapter 6](06-validation-and-reasoning.md)), stored in
a named graph, can be a facet of every layer: the worst severity of the report's results about
each feature, `violation`, `warning` or `info`, else `ok`. The map counts it, filters on it and
colours by it like any other facet, and a panel of several layers shares it. Store the report,
then name its graph in the shapes with `tts:qualityReport`:

<!-- test: file report.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .

[] a sh:ValidationReport ; sh:conforms false ;
  sh:result [ sh:focusNode ex:S01 ; sh:resultSeverity sh:Violation ] ,
    [ sh:focusNode ex:S02 ; sh:resultSeverity sh:Warning ] .
```

<!-- test: run -->
```sh
curl -s -X PUT 'http://localhost:7878/ds/data?graph=urn:report' -H 'Content-Type: text/turtle' --data-binary @report.ttl -o /dev/null
echo '@prefix tts: <http://w3id.org/tripletrail/shapes#> . <urn:my:set> a tts:ShapeSet ; tts:qualityReport <urn:report> .' > quality.ttl
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/files/_set.ttl' --data-binary @quality.ttl -o /dev/null
curl -s 'http://localhost:7878/ds/tiles/facets/Section' | grep -o '"key":"quality"[^]]*]'
```

<!-- test: output -->
```text
"key":"quality","more":false,"title":"Data quality","values":[{"count":10,"label":null,"value":"ok"},{"count":1,"label":null,"value":"violation"},{"count":1,"label":null,"value":"warning"}]
```

It is computed on the map only, as a `tts:select` facet: the OGC API and the other readers
have no such property. A class whose shape has a facet of key `quality` keeps its own.

A dataset validated graph by graph, one report per provider for instance, names each report
graph; their results count together, without a graph that combines them. A second report,
about another section:

<!-- test: file report-2.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .

[] a sh:ValidationReport ; sh:conforms false ;
  sh:result [ sh:focusNode ex:S03 ; sh:resultSeverity sh:Info ] .
```

<!-- test: run -->
```sh
curl -s -X PUT 'http://localhost:7878/ds/data?graph=urn:report-2' -H 'Content-Type: text/turtle' --data-binary @report-2.ttl -o /dev/null
echo '@prefix tts: <http://w3id.org/tripletrail/shapes#> . <urn:my:set> a tts:ShapeSet ; tts:qualityReport <urn:report>, <urn:report-2> .' > quality.ttl
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/files/_set.ttl' --data-binary @quality.ttl -o /dev/null
curl -s 'http://localhost:7878/ds/tiles/facets/Section' | grep -o '"key":"quality"[^]]*]'
```

<!-- test: output -->
```text
"key":"quality","more":false,"title":"Data quality","values":[{"count":9,"label":null,"value":"ok"},{"count":1,"label":null,"value":"info"},{"count":1,"label":null,"value":"violation"},{"count":1,"label":null,"value":"warning"}]
```

### Filter a line by its tracks

Some properties belong to the parts of a feature: a section of line has tracks, and each
track has its own ETCS level and speed. A shape can roll its facets up to the parent with
`tts:rollsUpTo`, the path from a part to its parent and the parent's class. The map then gives
the parent the parts' facets it lacks: a section matches a filter when one of its tracks does,
counts once per value of its tracks, and is coloured by its fastest track. Tracks of two
sections:

<!-- test: file tracks.ttl -->
```turtle
@prefix rail: <https://example.org/rail#> .

rail:T1 a rail:Track ; rail:isPartOf rail:S03 ; rail:etcs "2" ; rail:trackSpeed 160 .
rail:T2 a rail:Track ; rail:isPartOf rail:S03 ; rail:etcs "1" ; rail:trackSpeed 140 .
rail:T3 a rail:Track ; rail:isPartOf rail:S05 ; rail:etcs "1" ; rail:trackSpeed 120 .
```

The tracks' shape names their section through `rail:isPartOf`:

<!-- test: file Track.ttl -->
```turtle
@prefix rail: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .

rail:TrackShape a sh:NodeShape ;
  sh:targetClass rail:Track ;
  tts:rollsUpTo [ sh:path rail:isPartOf ; sh:class rail:Section ] ;
  sh:property [ sh:path rail:etcs ; tts:key "etcs" ; sh:name "ETCS level" ;
                tts:facet tts:Facet-Values ] ,
    [ sh:path rail:trackSpeed ; tts:key "trackSpeed" ; tts:facet tts:Facet-Range ] .
```

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/ds/data' -H 'Content-Type: text/turtle' --data-binary @tracks.ttl -o /dev/null
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/files/Track.ttl' --data-binary @Track.ttl -o /dev/null
curl -s 'http://localhost:7878/ds/tiles/facets/Section' | grep -o '"key":"etcs"[^]]*]'
curl -s 'http://localhost:7878/ds/tiles/facets/Section?etcs=2' | grep -o '"features":[0-9]*' | sed -n 1p
```

<!-- test: output -->
```text
"key":"etcs","more":false,"title":"ETCS level","values":[{"count":2,"label":null,"value":"1"},{"count":1,"label":null,"value":"2"}]
"features":1
```

S03 counts for both levels, S05 for level 1, and the filter on level 2 keeps S03. A filter
scoped to the tracks (`Track.etcs=2` on a map of several layers) leaves the sections alone. The
rolled-up facets are the map's only: the OGC API's sections have no `etcs`. A facet computed
with `tts:select` stays with the parts.

### Show the features with several values

S03 has tracks at level 1 and at level 2. A tile coloured by the level gives such a feature
`__mixed__`, which says that it has more than one value, not which. With `combinations=true` a
tile gives all its values as one text, and the facets count the features of each combination:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Section?combinations=true' | grep -o '"count":[0-9]*,"value":"\\u001f[12][^"]*"'
curl -s 'http://localhost:7878/ds/tiles/all/8/131/85.mvt?color.Section=etcs&combinations=true' | tr '\037' '|' | grep -ao '|1|[2|]*' | sort -u
```

<!-- test: output -->
```text
"count":1,"value":"\u001f1\u001f"
"count":1,"value":"\u001f1\u001f2\u001f"
|1|
|1|2|
```

The values are sorted, with the control character U+001F (`\u001f` in JSON, shown as `|` by the
second command) between them and at both ends. The `value` of a combination is the text that the
tiles carry, so a legend can list the combinations and a MapLibre style can match them:

```js
// The sections with a track at level 2, whatever their other levels.
["in", "\u001f2\u001f", ["get", "value"]]
```

`combinations` lists the 50 most frequent, each with its `values`, their labels and a `count`; a
feature counts in one combination only, so the counts add up to the features with a value. With
`measure=length` each has its `km` too. A feature with more values than fit in 2,048 bytes stays
`__mixed__`. The parameter works for `prop.` too, and leaves a range facet its highest number.

### Measure kilometres, and count features without a value

A scorecard asks how much of the network meets each value, not only how many features: so many
kilometres at ETCS level 1, so many without ETCS. `measure=length` adds `km` beside every count
of `/tiles/facets`: the geodesic length on the WGS 84 ellipsoid of the lines of the features
counted, as PostGIS gives `ST_Length(geom::geography)`. A feature's line is the geometry its
tiles draw; points and polygons add 0. The answer's `features` gets its `km` too. With
`missing=true`, each facet also gets `missing`, the features that have no value of it, with
their `count` (and `km` with `measure=length`). The filters and `bbox` apply as they do to the
counts. Without `measure` and `missing` the answer is as before. `measure` takes a
comma-separated list: `length`, and `sum:` with the key of a facet of numbers.

`{key}.missing=true` keeps the features without a value of the facet, in the facets, the tiles
and the feature list alike. Beside values of the same facet, a feature is kept when it has one of
them or none. The sections by ETCS level, in kilometres, then the sections without ETCS:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/ds/tiles/facets/Section?measure=length&missing=true' | grep -o '"key":"etcs"[^]]*]'
curl -s 'http://localhost:7878/ds/tiles/facets/Section?etcs.missing=true&measure=length' | grep -o '"features":[0-9]*,"km":[0-9.]*'
```

<!-- test: output -->
```text
"key":"etcs","missing":{"count":10,"km":325.994},"more":false,"title":"ETCS level","values":[{"count":2,"km":44.616,"label":null,"value":"1"},{"count":1,"km":19.504,"label":null,"value":"2"}]
"features":10,"km":325.994
```

Level 1 is on S03 and S05, 44.6 km, and level 2 on S03, 19.5 km (PostGIS gives the same to the
metre). A section on both levels counts in both, so the values' kilometres can add up to more
than the network's.

To add up a number that the features declare instead of their drawn length, use `measure=sum:`
([above](#add-up-a-number-of-the-features)).

The lengths are those of the facet index the map's warm-up makes, so they cost nothing per
request; until it is made, the first request with `measure` or `missing` makes it. A collection whose
geometries are not in CRS84 (or EPSG:4326) has no facet index: its `km` are `null`, and its
`missing` counts are queried.

### Show the features of a time

Features with a time, such as works on the network with a start and an end, can be shown for
a day or a span. The data:

<!-- test: file works.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ex:W1 a ex:Works ; ex:start "2026-03-01"^^xsd:date ; ex:end "2026-04-15"^^xsd:date ;
  geo:hasGeometry [ geo:asWKT "POINT(4.3606 50.8603)"^^geo:wktLiteral ] .
ex:W2 a ex:Works ; ex:start "2026-06-01"^^xsd:date ;
  geo:hasGeometry [ geo:asWKT "POINT(4.4824 51.0177)"^^geo:wktLiteral ] .
```

and a shape that says which properties are the time, with `tts:time` (`tts:Time-Start` and
`tts:Time-End`, or `tts:Time-Instant` for a moment):

<!-- test: file works-shape.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .

ex:WorksShape a sh:NodeShape ;
  sh:targetClass ex:Works ;
  tts:key "Works" ;
  tts:geometry [ sh:order 0 ; sh:path ( geo:hasGeometry geo:asWKT ) ] ;
  sh:property [ sh:path ex:start ; tts:key "start" ; tts:time tts:Time-Start ] ,
    [ sh:path ex:end ; tts:key "end" ; tts:time tts:Time-End ] .
```

The map's tiles and counts then take `datetime`, as the OGC API's items do: a day, or a span
`start/end` with `..` for an open end. (The two treat a feature without any time differently: the
map leaves it out, and the OGC API keeps it, as its standard asks.) On 1 April only the first works are on, from 1 May
none, and in July the second (it has no end):

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/ds/data' -H 'Content-Type: text/turtle' --data-binary @works.ttl -o /dev/null
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/files/works.ttl' --data-binary @works-shape.ttl -o /dev/null
for day in 2026-04-01 2026-05-01 2026-07-01; do
  echo "$day $(curl -s "http://localhost:7878/ds/tiles/facets/Works?datetime=$day" | grep -o '"features":[0-9]*')"
done
```

<!-- test: output -->
```text
2026-04-01 "features":1
2026-05-01 "features":0
2026-07-01 "features":1
```

TripleTrail does not guess which property is the time. Without `tts:time`, a client that sends
`datetime` gets every feature. The collection's description says so, and so does a header of the
answer, here for the stations:

<!-- test: run -->
```sh
curl -s -D - -o /dev/null 'http://localhost:7878/ds/ogc/collections/Station/items?datetime=2026-04-01' | tr -d '\r' | grep Ignored
```

<!-- test: output -->
```text
TripleTrail-Ignored: datetime
```

On the Map page, the clock button above the zoom shows the time: two sliders over the span of
the layers' times, from the earliest start or end that is known, or a date typed, or **One day**. The map, its counts, the OGC API links and
the page's link follow it (`datetime=` in the link). Layers without a `tts:time` keep all of
their features.

### Export and cite the map

The Map page's download button makes a PNG of the map as it is: the map with a scale bar, a
north arrow turned with it, the legend of the layers shown, and under it the base map's credit,
the dataset, its data version and the time shown. Give it a title, or keep the dataset's name.

**Cite this map**, the button beside it, gives a text to paste into a report or a paper: the
dataset and its data version (the store's write generation, and the version of its own shapes
when it has some, from `metadata."tripletrail:dataVersion"` of `/{ds}/tiles/style.json`), the
day, the link that opens the same map again, the time shown, and for every layer shown its OGC
API items and the SPARQL that picks its features under the filters, so a reader can run the
same query. A later write to the dataset changes its data version: the citation says which
data the map showed.

### Start a pack from RINF Atlas shapes

If you draw your data with [RINF Atlas](https://rinf-atlas.matdata.eu), its shapes (SHACL with
`atlas:` annotations) can start a pack: `tripletrail shapes import-atlas` writes them in TripleTrail's
`tts:` terms, one file per class. A shape for operational points:

<!-- test: file atlas/operational-point.ttl -->
```turtle
PREFIX atlas: <https://rinf-atlas.matdata.eu/ns#>
PREFIX sh: <http://www.w3.org/ns/shacl#>
PREFIX era: <http://data.europa.eu/949/>
PREFIX gsp: <http://www.opengis.net/ont/geosparql#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

<https://example.org/atlas/operational-point> a sh:NodeShape ;
  atlas:key "operational-point" ;
  sh:targetClass era:OperationalPoint ;
  atlas:color "#d62728" ;
  atlas:minZoom 0 ;
  atlas:order 10 ;
  atlas:geometryPath ( gsp:hasGeometry gsp:asWKT ) ;
  atlas:geometry "point" ;
  sh:property [ sh:path era:opName ; atlas:facet "opName" ; rdfs:label "Name" ; atlas:kind "text" ] .
```

<!-- test: run -->
```sh
tripletrail shapes import-atlas atlas --out rail-era 2>&1
grep -v '^@prefix' rail-era/operational-point.ttl
```

<!-- test: output -->
```text
wrote rail-era/operational-point.ttl
wrote rail-era/_set.ttl
left out: atlas:geometry on node shapes (1)

<https://example.org/atlas/operational-point>
    a sh:NodeShape ;
    sh:order 10 ;
    sh:property [
        sh:name "Name" ;
        sh:path <http://data.europa.eu/949/opName> ;
        tts:facet tts:Facet-Text ;
        tts:key "opName"
    ] ;
    sh:targetClass <http://data.europa.eu/949/OperationalPoint> ;
    tts:color "#d62728" ;
    tts:geometry [
        sh:order 0 ;
        sh:path ( geo:hasGeometry geo:asWKT )
    ] ;
    tts:key "operational-point" ;
    tts:labelStrip "\\s*\\(from \\d{4}-\\d{2}-\\d{2} until \\d{4}-\\d{2}-\\d{2}\\)$" ;
    tts:minZoom 0 .
```

A class whose features take their geometry from linked ones (`atlas:geometryFrom`) reads it
as RINF Atlas derives it, round after round: a hot axle box detector takes its track's
geometry, or, when the track has none, its track's section's. Each round is a geometry way of
its own, for the features the ways before it gave none: behind the link, then behind one and
two more links of the set:

<!-- test: file atlas/hot-axle-box-detector.ttl -->
```turtle
PREFIX atlas: <https://rinf-atlas.matdata.eu/ns#>
PREFIX sh: <http://www.w3.org/ns/shacl#>
PREFIX era: <http://data.europa.eu/949/>

<https://example.org/atlas/hot-axle-box-detector> a sh:NodeShape ;
  atlas:key "hot-axle-box-detector" ;
  sh:targetClass era:HABD ;
  atlas:geometryFrom [ sh:inversePath era:tracksideHabd ] .
```

<!-- test: run -->
```sh
tripletrail shapes import-atlas atlas --out rail-era > /dev/null 2>&1
grep -c 'sh:order' rail-era/hot-axle-box-detector.ttl
```

<!-- test: output -->
```text
3
```

The class's place in RINF Atlas's list becomes its place in the map's legend (`sh:order`).
`_set.ttl` hides the generated shapes from the map, so it shows the atlas's classes only, not
every class with a geometry. What TripleTrail has no reader for, here RINF Atlas's hint that the
class is drawn as points, is left out and counted. A record facet (`atlas:kind "record"`, such as
a track's raised pantographs at each speed) is named on a line of its own, `not carried over`,
for RINF Atlas to keep: a facet holds single values, not objects. RINF Atlas's views, in the folder's `views/`, become map views (`view-*.ttl`), and
their requirement checks (TEN-T, ERTMS) computed facets of the classes they check: meets,
data missing or does not meet, and for a section the best result of its tracks. The folder is a
pack for `--pack` or `shapes check`.

The describe pages work the same way from [rinf-describe](https://github.com/Matdata-eu/rinf-describe)'s
`shapes/` folder, copied into the pack as they are. Its rows, widgets and summaries read as
rinf-describe reads them. A row without `rd:key` is known by its name, so a track's *Part of*
replaces the one its superclass gives. A summary over the tracks says how many have no value
(`none (2)`). The *RINF parameters* tab lists every parameter by its RINF index, from the ERA
ontology loaded with the data. On ERA's Luxembourg sample, all 237 pages show the groups and
rows that rinf-describe shows, in the same order.

### File a feature under its most specific class

A feature typed with a class and its subclass is in both collections: a main station is a
station too, so the stations' layer and counts have it as well as the main stations'. A set
with `tts:mostSpecificOnly true`, about itself (a `tts:ShapeSet`), files each feature under the
most specific of its collections only, as RINF Atlas does. Which class is more specific comes
from `rdfs:subClassOf` in the data and in the shapes. Brussels-Central and Antwerp become main
stations, and the twelve stations (with the two added earlier in this chapter) still count
them:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/update --data-urlencode 'update=PREFIX ex: <https://example.org/rail#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
INSERT DATA { ex:MainStation rdfs:subClassOf ex:Station . ex:BXC a ex:MainStation . ex:ANT a ex:MainStation }' > /dev/null
curl -s 'http://localhost:7878/ds/tiles/facets/Station' | grep -o '"features":[0-9]*'
```

<!-- test: output -->
```text
"features":12
```

Version 4.0 of the pack says it for its stations and main stations:

<!-- test: file specific-pack.json -->
```json
{"name": "rail", "version": "4.0",
 "files": {"_set.ttl": "@prefix tts: <http://w3id.org/tripletrail/shapes#> . <https://example.org/pack/rail> a tts:ShapeSet ; tts:mostSpecificOnly true .",
           "Station.ttl": "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . <https://example.org/pack/rail#Station> a sh:NodeShape ; sh:targetClass <https://example.org/rail#Station> ; tts:refines true .",
           "MainStation.ttl": "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . <https://example.org/pack/rail#MainStation> a sh:NodeShape ; sh:targetClass <https://example.org/rail#MainStation> ; tts:refines true ."}}
```

<!-- test: run -->
```sh
curl -s -X PUT 'http://localhost:7878/$/datasets/ds/shapes/pack' --data-binary @specific-pack.json > /dev/null
curl -s 'http://localhost:7878/ds/tiles/facets/Station' | grep -o '"features":[0-9]*'
curl -s 'http://localhost:7878/ds/tiles/facets/MainStation' | grep -o '"features":[0-9]*'
curl -s 'http://localhost:7878/ds/ogc/collections/Station/items?f=json' | grep -o '"numberMatched":[0-9]*'
```

<!-- test: output -->
```text
"features":10
"features":2
"numberMatched":10
```

The tiles, the OGC API and the searches follow the same collections, and so do the REST API,
GraphQL and the Records page: Brussels-Central is a record of the main stations now, and no
longer one of the stations:

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' 'http://localhost:7878/ds/api/v1/Station/https%3A%2F%2Fexample.org%2Frail%23BXC'
curl -s -o /dev/null -w '%{http_code}\n' 'http://localhost:7878/ds/api/v1/MainStation/https%3A%2F%2Fexample.org%2Frail%23BXC'
```

<!-- test: output -->
```text
404
200
```

Classes that are subclasses of each other leave nothing out, and a feature of two unrelated
classes stays in both. `shapes import-atlas` writes the setting in the `_set.ttl` it makes.

### Shapes and an ontology in the data

Shapes and ontologies are data too: a Turtle file may hold the SHACL shapes of its classes or
the OWL ontology that declares them, and they stay triples you can query. They are not records,
so TripleTrail generates no shape for SHACL's own classes (`sh:NodeShape`, `sh:PropertyShape`…),
and the classes of OWL, RDF and RDFS (`owl:Class`, `owl:ObjectProperty`, `rdfs:Class`,
`rdf:Property`…) are only on the Search page and the describe pages: no map layer, OGC
collection, REST or GraphQL type, record form or AI class. Declare the stations as an OWL class
and give them a shape, in the data:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/update --data-urlencode 'update=PREFIX ex: <https://example.org/rail#>
PREFIX owl: <http://www.w3.org/2002/07/owl#>
PREFIX sh: <http://www.w3.org/ns/shacl#>
INSERT DATA { ex:Station a owl:Class . ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station }' > /dev/null
curl -s 'http://localhost:7878/ds/api/v1' | grep -o '"id":"[A-Za-z]*"'
curl -s 'http://localhost:7878/ds/search/classes' | grep -o '"class":"[^"]*owl#Class"'
```

<!-- test: output -->
```text
"id":"MainStation"
"id":"Section"
"id":"Station"
"id":"Track"
"id":"Works"
"id":"connection"
"class":"http://www.w3.org/2002/07/owl#Class"
```

The REST API has no `Class` or `NodeShape` among its types, and Search lists the ontology's classes after the records.
The server reads the shape where it is, as one of the dataset's shapes: see
[shapes that come with the data](#shapes-that-come-with-the-data).

## What you learnt

- The Map page, describe pages, the Search and Explore pages, OGC API Features, vector tiles and the REST API work on any
  dataset without configuration.
- The Shapes page changes names, order, groups and what each reader shows, as the dataset's
  own shapes, in versions you can roll back, or in the graph of a shape that the data holds.
- GIS tools connect to `/ds/ogc`, web maps to `/ds/tiles`, and developers to `/ds/api/v1`,
  with its docs page at `/$/ui/api/ds`; the API also writes records, checked against the
  dataset's own shapes.
- `clients/js` is a JavaScript client for queries, updates, graphs and the admin API.
- `--mcp` serves each dataset to AI agents at `/ds/mcp`, read-only and under the caller's access.
- `/ds/graphql` answers GraphQL queries over the same records, and writes them with
  mutations checked against the shapes; the **GraphQL** tab (`/$/ui/graphql/ds`,
  `/~/ds/graphql`) completes queries from the schema and has examples that run as they are.
- The dataset's shapes decide what they show, and can be customised, or come from a shape
  pack shared between datasets; `?dry=true` and `tripletrail shapes check` say what a new
  release of a pack would change first.

Next: [replacing Fuseki](11-fuseki.md).
