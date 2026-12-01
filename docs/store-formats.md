# Store formats before 1.0

This page lists every structure TripleTrail keeps on disk. For each one it gives the format
tag, the code that writes and reads it, and a verdict:

- **final**: the format stays as it is for 1.x;
- **cache**: built again whenever it is missing, damaged or of another version, so it may change
  in any release;
- **changes before 1.0 in #n**: a planned change of that format lands before 1.0.

It also says whether a later 1.x can add to the format in a way older 1.x builds skip safely.
Once 1.0 is out, the store formats are final (#506). A 1.x release then only adds what older
1.x stores still read. Every store change wanted for performance therefore lands before 1.0.
What a release may change is in the [compatibility policy](compatibility.md#the-store-format).

The code is in `crates/tripletrail-store/src/persist.rs` unless the table says otherwise. The
tags are the eight bytes a file starts with. Seven bytes name the kind of file and the last
digit is its version.

## How a store grows without a break

A store has three levels, and each protects its readers in its own way.

1. **The store directory's `FORMAT`** (`1`). It goes up only when an older build would misread
   the store as a whole, for example a new kind of log line. An older build refuses a store of
   a higher format before anything is read, replayed or cut (`check_format`). This refuses the
   store whether or not it uses the new feature, so no 1.x release may raise it.
2. **Each file's tag.** A newer version of a file that is needed to read the data (dictionary,
   namespaces, segments) is refused as "written by a newer TripleTrail" (`refuse_newer`), not
   as corrupt. Only stores that hold such a file are refused. This is how 0.2.0 added
   `OXGSDIC4` to `OXGSDIC7` without raising `FORMAT`. A later 1.x can do the same for an
   opt-in feature. A tag is eight bytes and its last one is the version: `0` to `9`, then `A`
   to `Z` for 10 to 35 (`tag_number`). The dictionary used `OXGSDIC9` in #456, so its next
   version is `OXGSDICA`, which every build from #456 on refuses as newer (a test checks
   it); a build from before reads any letter there as damage.
3. **New files in a checkpoint.** A checkpoint's `checksums` lists its files by name. An older
   build reads only the files it knows and ignores the rest, and it still checks their sums in
   a full verify. An older build that writes the next checkpoint does not carry such a file
   over. So a new file has to be one whose absence is safe: data the newer build builds again
   from the dictionary and the segments when the file is missing. This is the room a 1.x has
   to add a saved index or table without a break.

`tripletrail store info` shows the tag of every file of a dataset's current checkpoint against
the tags this build writes (the "written now" column below), and `tripletrail store upgrade`
rewrites the older ones, and raises `FORMAT` a step at a time, offline (#516). A checkpoint links
the files it does not change, so without it a file of an older version can stay in a store.

Inside a file there is no room to grow. A file's header gives the size of each part, and the
parts must add up to the file's length. An extra section at the end reads as damage. New data
therefore goes into a new file (level 3) or a new version of the file (level 2), never into
spare bytes of an old version.

## The store directory

| File | Format | Written and read by | Room for 1.x | Verdict |
|---|---|---|---|---|
| `FORMAT` | a decimal number, `1` | `write_format`, `check_format` | none by design: a higher number refuses every store | final; 1.x never raises it |
| `CURRENT` | the decimal number of the current checkpoint | `Disk::checkpoint`, `open` (checked against the files by `check_generations`) | none needed | final |
| `LOCK` | empty, held with a file lock | `lock` | none needed | final |
| `TIMELINE` | 32 hex digits, the store's timeline id | `timeline`, `timeline_of` | none needed | final |
| `RETIRED` | lines `generation length`, the last 64 retired logs | `record_retired`, `retired_len` | lines it cannot read are skipped | final |
| `render-wkt` | empty marker: WKT literals kept in binary form (`--render-wkt`) | `mark_render_wkt`, `render_wkt` | none needed | final |
| `wal-n.log` | text: `+ <quad> .` and `- <quad> .` in N-Quads, `C [millis]` ending a transaction, `L [millis]` for a bulk load that bypassed the log, `X name payload` for information a reader may go without | `Disk::append`, `scan_log_bytes` (a follower's `scan_log` too) | `X` lines, inside or between transactions, which every reader skips (#513); any other first byte reads as damage, so a line a reader must not miss still needs a new log version | final |
| `checkpoint-n/` | the checkpoint, below | | new files | as below |
| `runs/` | scratch segments of a bulk load, emptied when a load starts (`Spill`) | | | not a format |
| `stale-…` | an old checkpoint being deleted | `remove_stale` | | not a format |
| `pre-upgrade-<version>/` | the restore point of the last upgrade (#517): `checkpoint-n/` and `wal-n.log` hard-linked, copies of `CURRENT` and `FORMAT`, and `UPGRADE` with lines `upgraded-by <version>`, `generation <n>`, `time <millis>` and, once done, `upgraded <n>`; `.pre-upgrade-<version>/` while it is being made | `restore::take`, `restore_point`, `rollback` | unknown `UPGRADE` lines are ignored | final |
| `ROLLBACK` | the generation a `store rollback` goes back to, while it runs: a store with it is refused at open | `restore::rollback`, `check_no_rollback` | none needed | final |
| `BASE` (in a base backup) | lines `timeline …`, `generation …`, `transactions …`, `time …` | `write_base`, `read_base` | unknown lines are ignored | final |
| `HISTORY` (followers and promoted leaders) | JSON array of promotions | `crates/tripletrail-server/src/replication.rs` | unknown fields are ignored | final |
| `shapes/v1/`, `v2/`, … | the dataset's own shape set: Turtle files with JSON beside them | `crates/tripletrail-server/src/shapes.rs` | unknown JSON fields are ignored | final (part of the [configuration files](compatibility.md#what-counts-as-public-api)) |
| `namespaces.json` | RDF4J prefixes, a JSON object | `crates/tripletrail-server/src/rdf4j.rs` | as above | final |

## A checkpoint

| File | Format (written now; also read) | Written and read by | Room for 1.x | Verdict |
|---|---|---|---|---|
| `checksums` | text lines `name length crc32-hex`, written last | `write_checkpoint_files`, `read_sums` | new file names (level 3); a fourth field on a line reads as damage | final |
| `compact-keys` | empty marker: the dictionary may hold compact keys (#370) | `write_checkpoint_files`, `has_compact_keys` | none needed | final |
| `dict.bin`, `dict-1.bin`, … | `OXGSDIC3`, `OXGSDIC6`, `OXGSDIC8` or `OXGSDIC9`, by what the piece may hold (`dict_magic`); `8` and `9` (#456) hold the highest CRS tag of their compact WKT keys as a third header field; also reads `OXGSDIC1`, `2`, `4`, `5` and `7` | `write_dict`, `write_dict_compact`; `read_parts` | a new version, refused by older builds (level 2); a CRS tag past the build's table is refused the same way | **changes before 1.0 in #514** (term id kinds) |
| `namespaces.bin` | `OXGSNSP1` | `write_namespaces`, `read_namespaces` | a new version (level 2) | final |
| `dict.idx`, `dict-1.idx`, … | `OXGSDIX1`, with the hash function's check in its header | `write_index`, `read_index` | a cache: built again on the heap when it is missing, damaged or for another hash | cache |
| `geoms.bin`, `geoms-1.bin`, … | `OXGSGEO4` (boxes of geometries over 64 bytes, in CRS84, EPSG:4326 and the CRS table's CRSs, and the highest CRS tag, #456; then the lon/lat frame boxes of the projected geometries and the transform stamp, #522); also reads `OXGSGEO1`, `2` and `3` | `write_geoms`, `read_geometries` | an older build ignores a newer version, or a CRS tag past its table, and parses the geometries from the keys again; a file of another transform stamp is read without its frame boxes (level 2) | possibly **#494** (diagonal boxes) |
| `spog.seg`, `posg.seg`, `ospg.seg`, `psog.seg` | `OXGSSEG4`; also reads `OXGSSEG1` to `3` | `write_segment`, `read_segment_v4` | a new version (level 2) | final, unless **#6** lands |
| `gspo.seg`, `gpos.seg`, `gosp.seg`, `gpso.seg` | `OXGSSEG5`, a view that reads the blocks of the graph-last segment; `OXGSSEG4` when the blocks are its own | `write_graph_first`, `read_view` | a new version (level 2) | final, unless **#6** lands |
| `{perm}.{i}a.seg`, `{perm}.{i}r.seg` | `OXGSSEG4`: the runs of quads added and removed since the segment was written | `write_segment`, `read_parts` | a new version (level 2) | final |
| `stats.bin` | `OXGSSTA2`: the counts of each permutation, six or eight | `write_stats`, `read_stats` | a cache: counted again when it is missing, damaged or does not match | cache |
| `features.bin` | `OXGSFEA1`: the feature table (#678, decision record 0011 decision 8), below | `write_features`, `read_features` | a file of level 3: built again from the quads when it is missing, of another version or transform stamp, or fails its sum; never makes the store damaged | final (level 3) |

### Inside the dictionary and segments

The files above hold two encodings, and these are fixed with the files that hold them.

- **Term ids** (`crates/tripletrail-store/src/id.rs`) have 64 bits: a 4-bit kind and a 60-bit
  payload. Of the 16 kind values, 13 are stored: default graph (0), IRI (1), blank node (2),
  string (3), language string (4), typed (5), geometry (6), and the inline integer (7),
  boolean (8), triple (10), double (13), decimal (14) and date-time (15). Two live only inside
  a query, beside the stored ids: ephemeral (9), and the rows and columns of a query's result
  tables (11, told apart by the payload's lowest bit, #514). **Value 12 is free**, kept as the
  escape to more kinds (#514): a later inline type, such as `xsd:time`, `xsd:gYear` or a
  period, takes value 12 and names its sub-kind in the next bits of the payload, behind new
  dictionary and segment versions that older builds refuse (level 2). No stored kind changed
  value, so stores written before read unchanged. The values are final for 1.x.
- **Geometry records** (`crates/tripletrail-store/src/geobin.rs`) start with a CRS tag, then a
  geometry type (`1` point to `10` triangle). They sit in compact WKT keys and in `geoms.bin`.
  The tags (#456, decision record 0007):

  | Tag | CRS | Bytes |
  |---|---|---|
  | `0` | CRS84 | 1 |
  | `1` | EPSG:4326 | 1 |
  | `2` | any other IRI, in full after a `u32` length | 5 + the IRI |
  | `3` | `http://www.opengis.net/def/crs/EPSG/0/<n>` outside the table, `n` as a `u32` | 5 |
  | `4` to `99` | the fixed table `CRS_TABLE`: now `4` to `38`, Belgian Lambert 72 and 2008, the ETRS89 and WGS 84 UTM zones 28N to 38N, Web Mercator, ETRS89-LAEA, RD New, British National Grid, Lambert-93, LV95, Austria Lambert, Poland CS92, SWEREF99 TM, and ETRS89 (EPSG:4258, tag `37`) and ETRS89 with heights (EPSG:4937, tag `38`), appended by #524 | 1 |
  | `100` to `127` | kept for CRSs a store would name itself (not built: refused) | |
  | `0x80` | marks a packed record; the CRS tag follows its decimals | |

  A tag is chosen only when the IRI is exactly the table's or tag 3's spelling (the code in
  plain digits, no leading zero), so that the literal's text is written back byte for byte;
  any other spelling stays tag 2. The table is part of the format: an entry may be added at the
  end in any release, never renumbered or removed (a test pins it). The dictionary and
  geometry files record the highest tag they use, so a build with a shorter table refuses
  only the stores that use the newer entries (the dictionary, as written by a newer
  TripleTrail) or leaves their geometry files and parses again: a table entry added later
  needs no new file version. A store written before #456 has tag 2 records for every CRS:
  `tripletrail store info` lists its dictionary (`OXGSDIC5` or `OXGSDIC7`) and geometry
  (`OXGSGEO3`) files as older, and `tripletrail store upgrade` writes them again with the short
  tags, each literal's text unchanged (tested on a store 0.3.0 wrote,
  `crates/tripletrail-store/tests/fixtures/crs-tags-0.3.0`). Without the upgrade, the store
  opens and works as before: a checkpoint writes a new dictionary piece, and any piece it writes
  anew, in this build's version, and a record of a table CRS gets its short tag whenever its key
  is written again; the pieces it links keep theirs. An unknown geometry type reads as an
  invalid geometry.

  Before #524, an ETRS89 literal (EPSG:4258) was read as EPSG:4326 and got tag `1`, so its
  `geof:getSRID`, function results and exports said WGS 84. Its text was kept. ETRS89 now has
  its own tags (`37`, and `38` for EPSG:4937), appended to the table under the same
  `OXGSGEO4`. A geometry file of format 1 to 3 may hold such literals under tag `1`, so
  TripleTrail ignores the EPSG:4326 records and boxes of those files and parses those literals
  again from their keys each time it opens; the records of the other CRSs are used as before.
  A checkpoint links such a file unchanged, so this lasts until `tripletrail store upgrade`
  writes it anew in format 4. Dictionary keys
  were never written with tag `1` for an ETRS89 literal (its text differs from the tag's
  spelling, so it stayed tag `2`), and need nothing.

- **Frame boxes** (#522, decision record 0011). Beside its source-CRS boxes, `OXGSGEO4` keeps
  the box in the lon/lat index frame (CRS84) of every geometry in a projected CRS with a
  transform to CRS84 here (tags `4` to `99`, and tags `2` and `3` that transform), short ones
  too: four `f32` rounded outward, from the vertices with every edge densified to at most a
  kilometre in the CRS's unit (10 m past 80 degrees of latitude, where a parallel curves fast),
  padded by 1e-6 degree (and 1e-4 more on a pole's side past 80 degrees). A geometry whose transform fails at a
  vertex (or lands off the globe), or whose box is wider than 180 degrees, gets none. The
  file ends with the frame boxes after the CRS tags (their ordinals, padded, then their
  corners), and a trailer of six `u64`: count, records' length, boxes' count, highest CRS
  tag, **transform stamp** (`tripletrail_geo::TRANSFORM_VERSION`) and frame boxes' count. A
  file of another stamp is read without its frame boxes, which are computed again when asked
  for, and written anew at the next checkpoint. No tagged release wrote `OXGSGEO4` before, so
  the version did not change; a file main wrote between #456 and #522 (a trailer of four
  words) does not read as format 4 and is parsed from the keys again. The stored coordinates
  and the literals' text are unchanged: a frame box only chooses candidates.
  `Snapshot::geometry_frame_box` reads it. A projected geometry takes about 20 bytes more.

- **The feature table** (#678, decision record 0011 decision 8). `features.bin` holds one row
  per feature and geometry literal, for every `?f geo:hasGeometry ?g . ?g geo:asWKT ?wkt` and
  `?f geo:hasDefaultGeometry ?g . ?g geo:asWKT ?wkt` in any graph whose literal is a valid
  geometry, sorted by feature and then literal: one table for every class, not one per class.
  It starts with `OXGSFEA1` and three `u64`: the transform stamp of #522, the rows, and a word
  kept zero. Each row is 40 bytes: the feature's id and the literal's id (`u64`), the
  literal's frame box (4 `f32`, NaN when it has none) and its CRS tag (`u32`, then a zero
  `u32`), little-endian. It is written with each checkpoint and listed in `checksums`, but
  as a file of level 3 (decision record 0009 decision 3): one that is missing, of another
  version or stamp, or that fails its sum (checked when it is first used, never by the check
  of the store's files) is built again from the quads without a word, and written anew by
  the next checkpoint. Each commit patches it, the write-ahead log's replay at open too: the
  rows of each feature the commit touched, directly or through its geometry, are found again,
  and a commit that touches no `geo:hasGeometry`, `geo:hasDefaultGeometry` or `geo:asWKT`
  triple leaves it as it is. A change that is not a commit (a bulk load) builds it again on
  its next use. Older builds leave the file alone and do not carry it over.
  `Snapshot::class_features` reads a class's rows by merging the class's `?f a C` range with
  it. On 500,000 features (half Lambert 72 points, half CRS84 squares) it takes 20 MB, builds
  in 0.47 s (a bulk load of them takes 7.5 s), and gives a class's rows in 0.1 s against 0.8 s
  through the quad indexes.

## Outside the store directory

| Structure | Format | Where | Verdict |
|---|---|---|---|
| Routing networks and contraction hierarchies | `OXGRAPH1` (`crates/tripletrail-routing/src/persist.rs`) | `<location>/<dataset>.networks/` | cache: a file of another version reads as nothing and is built again |
| `tt:nearest` vector graphs | `TTVECG01` (`crates/tripletrail/src/vector.rs`) | `<location>/<dataset>.networks/vectors/` | cache: a file that does not read back is ignored and built again |
| Store backups and base backups | a copy of the store directory (a tar archive over replication), with `BASE` | `POST /$/backup/{name}?kind=store`, `/$/replication/{name}/base` | final, as the files they hold |
| Archived logs | `wal-n.log` as above | the archive directory | as the log |
| Replication stream | the bytes of `wal-n.log`, with `X-TripleTrail-Store-Format` and `X-TripleTrail-Log-End` headers | `crates/tripletrail-server/src/replication.rs` | as the log: a follower stops on a leader of a newer `FORMAT` |

## Kept in memory only

These are built at start or on first use and have no files in 0.2.0. Saving one later is a new
checkpoint file (level 3), so it needs no break and can land in any 1.x.

- the spatial index's packed R-tree (saving it is #491);
- the full-text index;
- the map's facet index and caches (#483);
- the string ranks (`crates/tripletrail-store/src/ranks.rs`);
- the joins' and the map's own structures built from the feature table (#679 to #681); the
  table itself is saved as `features.bin` since #678.

## Planned format changes

| Issue | What changes on disk | Benefit | Cost | Before 1.0? |
|---|---|---|---|---|
| user CRS tags (100 to 127) | a table of the store's own CRS IRIs, kept with the checkpoint and logged before its first use | 4 B less per geometry in a CRS outside the EPSG registry | a new log line (#513) and checkpoint file | not required: only when a user needs it (decision record 0007) |
| #6 default-graph-only layout | the graph-first segments left out at creation | up to a third less index memory and build time for data in the default graph only | slower `GRAPH ?g` patterns, and a second layout to test. An older build would take the missing files for damage, so a left-out permutation needs a file of a new segment version that it refuses | decide before the release candidate: after 1.0 it fits only as an opt-in that older 1.x refuse |
| #491 saved R-tree | a new checkpoint file | start-up without the rebuild: 11.3 GB of the 13.7 GB heap after an OSM Europe start was the index built at start | the file's size, about that of the boxes | not required: a new file (level 3) |
| #492 grid-cell coverings | a new checkpoint file | 1.26x to 5.8x on spatial self-joins in libspatialjoin (SIGSPATIAL 2025), from fewer exact tests | covering size per large polygon; build time at checkpoint | not required: a new file (level 3) |
| #493 feature, geometry and box table | one new checkpoint file for every class, `features.bin` (#678, landed); its use in joins, the map warm-up and the index build follows (#679 to #681) | joins and the map read their sides instead of building them at every start (minutes at 1B triples) | 40 bytes per feature and literal, and building it at checkpoints after a bulk load (about 6 % of the load above) | not required: a new file (level 3) |
| #494 diagonal boxes | 8 more bytes per saved box: a new `geoms.bin` version, or a file of its own | 1.11x to 1.15x on self-joins in libspatialjoin, from fewer false candidates | if `geoms.bin` changes, an older build parses every geometry again at open; a file of its own avoids that | not required if it is a file of its own (level 3) |

#491, #492, #493 and, as a file of its own, #494 can land after 1.0 without a break. They stay in
v0.4.0 for their own reasons: the speed of v1.0, and #493 and #491 sharing a design.

## Checking this page

`cargo test -p tripletrail-server --test upgrade_in_place` serves the files every release
wrote with the current code, and the Upgrade forward workflow has the latest release serve a
dataset the current code wrote (see [the store](store.md)). The tags above are the constants at
the top of `persist.rs`:

```sh
grep -rnoE 'b"[A-Z0-9]{6,8}"' crates/*/src --include=*.rs | sort -u -t: -k3
```
