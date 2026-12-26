# GeoParquet

With the `geoparquet` feature (on by default in the `tripletrail` binary and the Python package),
`engine.export_geoparquet(query, writer, &options)` writes the results of a `SELECT` as a
GeoParquet 2.0 file, and `engine.load_geoparquet(reader, &mapping)` loads one as triples.
Export wrote GeoParquet 1.1 (WKB in plain binary columns, `geo` version `1.1.0`) before #530;
it now writes GeoParquet 2.0.0, final since November 2026, whose geometry columns are
of Parquet's `GEOMETRY` type. Import reads both.

- **Export**: one column per variable, typed from its values (integers as `INT64`,
  `xsd:decimal` as `DECIMAL(38, s)`, doubles, booleans, anything else as text). A column whose
  values are all geometry literals is a WKB geometry column of Parquet's `GEOMETRY` logical type
  (GeoParquet 2.0, #530), with its CRS on the type: none for CRS84 and EPSG:4326 (Parquet's
  default, longitude and latitude: the writer leaves out either name), `EPSG:<code>` (or
  `ExportOptions::projjson`) for another CRS, `srid:0` for an unknown one (`<http://www.opengis.net/def/crs/OGC/0/unknown>`). The `geo`
  metadata (version `2.0.0`) restates it as PROJJSON (none for CRS84; EPSG:4326's in full;
  another CRS's from `ExportOptions::projjson`, or a PROJJSON holding only its `id`, which
  GeoPandas refuses; `null` for unknown), with the geometry types, the extent and, with
  `--epoch`, the coordinate epoch. Parquet writes each row group's bounding box in its
  geospatial statistics, and the first geometry column also gets a `bbox` covering column, so
  readers (`geopandas.read_parquet(bbox=...)`, DuckDB) skip row groups outside an area.
  A variable whose geometries are in several CRSs is an error, unless `--split-crs`
  (`ExportOptions::split_crs`) writes one column per CRS, `<variable>_<crs>` (`geom_crs84`,
  `geom_epsg31370`, `geom_unknown`), each row's geometry in the column of its CRS and null in
  the others, or `--crs <IRI, EPSG:code or CRS84>` (`ExportOptions::crs`, Python `crs=`) transforms every geometry to
  one CRS (a geometry that does not transform is an error naming its row).
  A line of one point, or a ring of fewer than four, is written as null: GeoPandas, QGIS and
  other readers that use GEOS cannot open a file with one. The export then warns with the number
  of such rows and the first one, and it warns when a geometry literal that cannot be read makes
  a column text. The command writes the warning to standard error, the server sends it as
  `TripleTrail-Warning` and logs it, Python gives a `UserWarning`, and in Rust it is in
  `ExportStats::warnings` (#2283).
- **Import**: each row gets a subject from an IRI template (`http://example.org/station/{id}`,
  values percent-encoded, or `{+feature}` for a column of IRIs, used as is), a
  `<predicate_prefix><column>` triple per value, an optional `rdf:type`, and each WKB geometry
  column as `geo:hasGeometry <subject/geometry>` with a `geo:Geometry` node and its
  `geo:asWKT`. A bounding box keeps only the rows whose geometry intersects it, and skips whole
  row groups by their `bbox` statistics. The geometry columns are those of the `geo` metadata,
  or, in a file without it, the columns of the Parquet `GEOMETRY` type. The CRS is the `geo`
  metadata's: CRS84 when it has no `crs`, and unknown when `crs` is `null`, as the GeoParquet
  specification says (#530; before, `null` was read as CRS84): such geometries are tagged
  `<http://www.opengis.net/def/crs/OGC/0/unknown>` (planar operations only), and `load` warns.
  Without `geo` metadata, the Parquet type's `crs` gives it (`EPSG:<code>`, `srid:0` for
  unknown, `srid:<n>` as EPSG, PROJJSON). A column's `epoch` is kept on each of its geometries
  as `<geometry> <predicate_prefix>epoch "2021.47"^^xsd:double`. GeoArrow native encodings are
  not read yet.

```sh
tripletrail export --location /data/tripletrail --dataset kg --query @features.rq features.parquet
tripletrail export --location /data/tripletrail --dataset kg --query @mixed.rq --split-crs mixed.parquet
tripletrail export --location /data/tripletrail --dataset kg --query @mixed.rq --crs EPSG:3812 --epoch 2024.5 lambert2008.parquet
tripletrail load --location /data/tripletrail --dataset kg --subject '{+feature}' features.parquet
tripletrail load --location /data/tripletrail --dataset kg --subject 'https://example.org/b/{id}' \
  --predicate-prefix https://example.org/def# --class https://example.org/def#Building \
  --bbox 4.2,50.7,4.5,50.95 buildings.parquet
```

The server answers a `SELECT` as GeoParquet for `Accept: application/vnd.apache.parquet` or
`?format=parquet` (with the default options: a variable mixing CRSs is an error there). From
Python: `Engine.export_geoparquet(query, output=None, crs=None, split_crs=False, epoch=None)`
(bytes without `output`) and `Engine.load_geoparquet(input, subject=..., predicate_prefix=..., class_=...,
to_graph=..., bbox=...)`.

On 251k RINF features (25 country graphs, points, lines and polygons), an export and re-import
gives back the same geometries, byte for byte as WKB. The GeoParquet file is 28 MB against
194 MB of N-Triples for the same triples, and loads in 1.4 s against 1.2 s: the store keeps
WKT text, so each WKB geometry is written out as text on import.
