# Store formats before 1.0

This page lists every structure TripleTrail keeps on disk. For each one it gives the format
tag, the code that writes and reads it, and a verdict:

- **final**: the format stays as it is for 1.x;
- **cache**: built again whenever it is missing, damaged or of another version, so it may change
  in any release;
- **changes before 1.0 in #n**: a planned change of that format lands before 1.0 (no structure has one left).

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
| `wal-n.log` | text: `+ <quad> .` and `- <quad> .` in N-Quads (what it does not allow in an IRI as `\u0020` escapes; a reader checks no IRI, and also takes one written without them), `C [millis]` ending a transaction, `L [millis]` for a bulk load that bypassed the log, `X name payload` for information a reader may go without | `Disk::append`, `scan_log_bytes` (a follower's `scan_log` too) | `X` lines, inside or between transactions, which every reader skips (#513); any other first byte reads as damage, so a line a reader must not miss still needs a new log version. There is always one beside a checkpoint, empty or not: a store without it is refused (`check_log`) | final |
| `checkpoint-n/` | the checkpoint, below | | new files | as below |
| `runs/` | scratch segments of a bulk load, emptied when a load starts (`Spill`) | | | not a format |
| `stale-…` | an old checkpoint being deleted | `remove_stale` | | not a format |
| `pre-upgrade-<version>/` | the restore point of the last upgrade (#517): `checkpoint-n/` (without its `spatial.key` and any `*.tmp`, #748: a cache, built again after a rollback) and `wal-n.log` hard-linked, copies of `CURRENT` and `FORMAT`, and `UPGRADE` with lines `upgraded-by <version>`, `generation <n>`, `time <millis>` and, once done, `upgraded <n>`; `.pre-upgrade-<version>/` while it is being made | `restore::take`, `restore_point`, `rollback` | unknown `UPGRADE` lines are ignored | final |
| `spatial-<generation>-<timeline>.idx` | `OXGSSPX1`: the spatial index's packed trees and slots (#491), named by its origin, the key of the checkpoint it was first written for; checkpoints whose index did not change name it in their `spatial.key`. A save that writes a full file removes the others; a save of a tree's changes only writes a delta beside it (#702) | `SpatialIndex::save`, `SpatialIndex::open_saved` | a cache: built again when it is missing, damaged (its own CRC-32), or saved for another set of indexed predicates or transform stamp | cache |
| `spatial-<generation>-<timeline>.<n>.dlt` | `OXGSSPD1`: every change to the spatial index since the full file of that origin (#702): slots added, each tree's removed slots and added entries, and the literals left out and CRS counts in full. Cumulative: one per full file is used, number `n` from 1; written to a `.tmp`, synced and renamed before the key that names it, and the older deltas of the same full file are removed after that key | `SpatialIndex::save`, `SpatialIndex::open_saved` | a cache: the index is built again when it is missing, damaged (its own CRC-32), or not of the full file the key names | cache |
| `ROLLBACK` | the generation a `store rollback` goes back to, while it runs: a store with it is refused at open | `restore::rollback`, `check_no_rollback` | none needed | final |
| `BASE` (in a base backup) | lines `timeline …`, `generation …`, `transactions …`, `time …` | `write_base`, `read_base` | unknown lines are ignored | final |
| `HISTORY` (followers and promoted leaders) | JSON array of promotions, each with the `epoch` it raised (#778) | `crates/tripletrail-server/src/replication.rs` | unknown fields are ignored | final |
| `EPOCH` (promoted or fenced leaders, #778) | a decimal number, the leader's epoch; none is 0 | `read_epoch`, `write_epoch` in `crates/tripletrail-server/src/failover.rs` | none needed; a new file (level 3) that older releases ignore | final |
| `shapes/v1/`, `v2/`, … | the dataset's own shape set: Turtle files with JSON beside them | `crates/tripletrail-server/src/shapes.rs` | unknown JSON fields are ignored | final (part of the [configuration files](compatibility.md#what-counts-as-public-api)) |
| `namespaces.json` | RDF4J prefixes, a JSON object | `crates/tripletrail-server/src/rdf4j.rs` | as above | final |

## A checkpoint

| File | Format (written now; also read) | Written and read by | Room for 1.x | Verdict |
|---|---|---|---|---|
| `checksums` | text lines `name length crc32-hex`, written last | `write_checkpoint_files`, `read_sums` | new file names (level 3); a fourth field on a line reads as damage | final |
| `compact-keys` | empty marker: the dictionary may hold compact keys (#370) | `write_checkpoint_files`, `has_compact_keys` | none needed | final |
| `dict.bin`, `dict-1.bin`, … | `OXGSDIC3`, `OXGSDIC6`, `OXGSDIC8` or `OXGSDIC9`, by what the piece may hold (`dict_magic`); `8` and `9` (#456) hold the highest CRS tag of their compact WKT keys as a third header field; also reads `OXGSDIC1`, `2`, `4`, `5` and `7` | `write_dict`, `write_dict_compact`; `read_parts` | a new version, refused by older builds (level 2); a CRS tag past the build's table is refused the same way | **final** (the term id kinds changed in #514, done; see below) |
| `namespaces.bin` | `OXGSNSP1` | `write_namespaces`, `read_namespaces` | a new version (level 2) | final |
| `dict.idx`, `dict-1.idx`, … | `OXGSDIX1`, with the hash function's check in its header | `write_index`, `read_index` | a cache: built again on the heap when it is missing, damaged or for another hash | cache |
| `geoms.bin`, `geoms-1.bin`, … | `OXGSGEO4` (boxes of geometries over 64 bytes, in CRS84, EPSG:4326 and the CRS table's CRSs, and the highest CRS tag, #456; then the lon/lat frame boxes of the projected geometries and the transform stamp, #522); also reads `OXGSGEO1`, `2` and `3` | `write_geoms`, `read_geometries` | an older build ignores a newer version, or a CRS tag past its table, and parses the geometries from the keys again; a file of another transform stamp is read without its frame boxes (level 2) | **final** (#494, diagonal boxes, dropped) |
| `spog.seg`, `posg.seg`, `ospg.seg`, `psog.seg` | `OXGSSEG4`; also reads `OXGSSEG1` to `3` | `write_segment`, `read_segment_v4` | a new version (level 2) | **final** (#6, a default-graph-only layout, dropped) |
| `gspo.seg`, `gpos.seg`, `gosp.seg`, `gpso.seg` | `OXGSSEG5`, a view that reads the blocks of the graph-last segment; `OXGSSEG4` when the blocks are its own | `write_graph_first`, `read_view` | a new version (level 2) | **final** (#6, a default-graph-only layout, dropped) |
| `{perm}.{i}a.seg`, `{perm}.{i}r.seg` | `OXGSSEG4`: the runs of quads added and removed since the segment was written | `write_segment`, `read_parts` | a new version (level 2) | final |
| `stats.bin` | `OXGSSTA2`: the counts of each permutation, six or eight | `write_stats`, `read_stats` | a cache: counted again when it is missing, damaged or does not match | cache |
| `spatial.key` | `OXGSSPK2`, then five `u64`: the origin of the index file that holds this checkpoint's spatial index, the checkpoint's key (generation, timeline) and the number of its delta (0 for none, #702), and their CRC-32 (#491); a build that reads only `OXGSSPK1` builds the index; written after `checksums` and not listed there | `SpatialIndex::save`, `link_saved`, `open_saved` (`crates/tripletrail-spatial/src/index/saved.rs`) | a cache: the index is built again when it is missing, damaged or for another checkpoint | cache |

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
  tag, **transform stamp** (`tripletrail_geo::transform_stamp_for`: `TRANSFORM_VERSION` in the
  low 32 bits, a hash of the BD72 grid in use, or 0, in the high ones, or `0xffffffff` when no
  record with a frame box is in EPSG:31370, #1033; `tripletrail disk-usage` shows it, #523) and
  frame boxes' count. A file whose stamp is not current (`tripletrail_geo::stamp_is_current`:
  another `TRANSFORM_VERSION`, or another grid with a record in EPSG:31370, which the open reads
  the frame boxes' records' CRSs for; version 1 stays current next to version 2 unless a record is
  in EPSG:4087, 32662 or 32663, #2053) is read without its frame boxes, which are computed again
  when asked for, and written anew at the next checkpoint. No tagged release wrote `OXGSGEO4` before, so
  the version did not change; a file main wrote between #456 and #522 (a trailer of four
  words) does not read as format 4 and is parsed from the keys again. The stored coordinates
  and the literals' text are unchanged: a frame box only chooses candidates.
  `Snapshot::geometry_frame_box` reads it. A projected geometry takes about 20 bytes more.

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

- the full-text index;
- the map's facet index and caches (#483);
- the string ranks (`crates/tripletrail-store/src/ranks.rs`);
- the per-class feature, geometry and box table that joins and the map build again (#493).
  Saving it was tried and dropped (#693): read from a file, a join's side came 2 to 5 times
  slower than from the boxes held in memory (#679). Builds of main between #678 and #693 wrote
  it as `features.bin`; a store that has one opens, does not check it, and leaves it with its
  checkpoint.

## Planned format changes

| Issue | What changes on disk | Benefit | Cost | Before 1.0? |
|---|---|---|---|---|
| user CRS tags (100 to 127) | a table of the store's own CRS IRIs, kept with the checkpoint and logged before its first use | 4 B less per geometry in a CRS outside the EPSG registry | a new log line (#513) and checkpoint file | not required: only when a user needs it (decision record 0007) |
| #6 default-graph-only layout | the graph-first segments left out at creation | up to a third less index memory and build time for data in the default graph only | slower `GRAPH ?g` patterns, and a second layout to test. An older build would take the missing files for damage, so a left-out permutation needs a file of a new segment version that it refuses | dropped ([#6](https://github.com/Matdata-eu/tripletrail/issues/6), decision record 0009): the graph-first views of `OXGSSEG5` already cost under 10 % of load time, disk and memory (#630) |
| #491 saved R-tree | done: `spatial-*.idx`, its deltas `spatial-*.dlt` (#702) and the checkpoint's `spatial.key` | start-up without the rebuild: 11.3 GB of the 13.7 GB heap after an OSM Europe start was the index built at start | the file's size, about that of the boxes | not required: a new file (level 3) |
| #492 grid-cell coverings | dropped | 1.26x to 5.8x on spatial self-joins in libspatialjoin (SIGSPATIAL 2025), from fewer exact tests | covering size per large polygon; build time at checkpoint | no: measured under 10 % on TripleTrail's joins ([#492](https://github.com/Matdata-eu/tripletrail/issues/492)) |
| #493 feature, geometry and box table | dropped (#693) | joins read their sides 2 to 5 times slower from it than from the boxes in memory (#679) | 258 MB and checkpoint time on 32.9M triples | no |
| #494 diagonal boxes | dropped | 1.11x to 1.15x on self-joins in libspatialjoin, from fewer false candidates | 8 more bytes per saved box | no: measured well under 10 % on TripleTrail's joins ([#494](https://github.com/Matdata-eu/tripletrail/issues/494)) |

Were they wanted later, #492 and #494 could still come after 1.0 as files of their own (level 3),
as #491 did, without a break.

## Checking this page

`cargo test -p tripletrail-server --test upgrade_in_place` serves the files every release
wrote with the current code, and the Upgrade forward workflow has the latest release serve a
dataset the current code wrote (see [the store](store.md)). The tags above are the constants at
the top of `persist.rs`:

```sh
grep -rnoE 'b"[A-Z0-9]{6,8}"' crates/*/src --include=*.rs | sort -u -t: -k3
```
