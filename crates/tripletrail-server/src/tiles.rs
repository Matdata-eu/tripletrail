//! `/{ds}/tiles/{collection|all}/{z}/{x}/{y}.mvt`: Mapbox Vector Tiles of a dataset (#138), in
//! Web Mercator (EPSG:3857, the XYZ scheme of web maps). A layer per collection the `map`
//! reader reads (see [`crate::ogc::collections_for`]), named by its id; each feature carries
//! its IRI as `iri`. Tiles are cached in memory (capped in bytes) per store generation and shapes
//! version, so a write or a change of the shapes invalidates them.

use crate::View;
use crate::admin::Entry;
use crate::geometry_ways::Rank;
use crate::ogc::{Collection, Facet, collections_for, data_version, run, visible};
use crate::{HttpError, Params, Reply, State};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tripletrail::geo::mvt::{Feature, as_mvt_geom_simplified, encode_tile};
use tripletrail::geo::parse_wkt_literal;
use tripletrail::oxigraph::model::{Literal, NamedNode, Term};
use tripletrail::shapes::{PALETTE, Reader};

pub(crate) mod features;
pub(crate) mod matches;

const GEOF: &str = "http://www.opengis.net/def/function/geosparql/";
const WKT: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";
const EPSG3857: &str = "http://www.opengis.net/def/crs/EPSG/0/3857";
/// Half the width of the Web Mercator square, in metres.
const HALF: f64 = 20_037_508.342_789_244;
const EXTENT: u32 = 4096;
/// Tile units around the tile kept, so lines and symbols cross tile edges cleanly.
const BUFFER: u32 = 64;
/// Below this zoom, lines and polygons are simplified to [`SIMPLIFY_UNITS`] tile units.
const SIMPLIFY_BELOW: u32 = 14;
const SIMPLIFY_UNITS: f64 = 1.0;
/// Below this zoom a layer of more than [`CROWDED`] features is generalised (#92):
/// [`LOW_EXTENT`] units a side instead of [`EXTENT`], and one feature per position, the one
/// drawn on top (the last), as a country or a continent then shows far more features than
/// pixels. Lines and polygons smaller than a unit are left out. A layer of fewer keeps every
/// feature.
const LOW_ZOOM_BELOW: u32 = 8;
const LOW_EXTENT: u32 = 512;
const CROWDED: usize = 1000;
/// From [`LOW_ZOOM_BELOW`] to below this zoom (a collection's `tts:mergeBelow` when it has one)
/// a line, polygon or point smaller than a screen pixel shares its pixel with
/// the other small features there (#597): one of them is sent, the one drawn on top (the last),
/// with its number instead of its IRI (#261), as tile generators reduce what cannot be told
/// apart on screen (a third of a z9 tile's features in the dataset of the tile audit, #593). Features
/// a pixel or larger keep their IRI. From this zoom every feature is sent.
const MERGE_BELOW: u32 = 13;
/// Tile units in a screen pixel: a tile of [`EXTENT`] units is drawn 256 pixels wide.
const PIXEL: f64 = EXTENT as f64 / 256.0;
/// Deepest zoom served.
const MAX_ZOOM: u32 = 24;
/// Features in one layer of one tile. A layer drawn from its facet index is thinned past it
/// (#597): one feature per pixel, per two pixels, and so on until they fit. One read with a
/// query is refused (`413`): its rows come in no order, so those read first are a region of
/// the tile rather than a spread of it.
const MAX_FEATURES: usize = 200_000;
/// Features of a facet index near a tile up to which its layer is drawn thinned (#597); past
/// it, the layer is read with its query and refused.
const THIN_FROM: usize = 16 * MAX_FEATURES;
/// Bytes the tile builds of a dataset may hold at once (#633), when it has no memory quota;
/// with one, a quarter of it, at most this.
const BUILD_BYTES: usize = 1 << 30;
/// A build reading rows takes its part of the budget in steps of this many bytes, at most an
/// eighth of the budget (#633), to keep the shared counter cheap.
const TAKE_STEP: usize = 1 << 20;
/// Bytes of tiles kept in the cache of a dataset; the least recently used go first.
const CACHE_BYTES: usize = 256 << 20;
/// A layer tile larger than this is made again on every request rather than kept.
const CACHE_TILE_BYTES: usize = 4 << 20;
pub(crate) const MEDIA_TYPE: &str = "application/vnd.mapbox-vector-tile";

/// Dataset id, data version (store generation, shapes version), layer, z, x, y.
/// Dataset, grants' fingerprint (#203), data version, collection, z, x, y.
type Key = (u64, Option<u64>, (u64, Option<u64>), String, u32, u32, u32);

/// The map's caches of one dataset in this module (#584), held by its [`crate::map_state::MapState`]
/// and dropped with it: what was a process-wide static keyed by dataset each.
pub(crate) struct TileCaches {
    /// Layer tiles and gzipped answers.
    cache: Mutex<TileCache>,
    /// Previews of proposed shapes (`POST /{ds}/tiles/preview`).
    previews: Mutex<Previews>,
    /// Whether the map is being warmed again after a write, by [`warm_in_background`] or by
    /// the server's map watch ([`crate::Handle::rewarm_map`]).
    warming: Arc<std::sync::atomic::AtomicBool>,
    /// Bytes the dataset's tile builds hold now, by their [`Budget`] (#633).
    building: Arc<std::sync::atomic::AtomicUsize>,
    /// The labels of facet values (#260).
    labelled: Mutex<Labelled>,
    /// The unfiltered facets of each collection with `measure=` (#591).
    measured: Mutex<HashMap<UnfilteredKey, serde_json::Value>>,
    /// The unfiltered facet counts of each collection, for the data version they were counted on.
    unfiltered: Mutex<HashMap<UnfilteredKey, serde_json::Value>>,
    /// The features of each collection without a geometry, by name (None: too many to name),
    /// for the data version they were read on (#879): a filtered facets request names them
    /// in place of the geometry test, and their query took 1.4 s on RINF's running tracks.
    undrawn: Mutex<HashMap<UnfilteredKey, Arc<Option<Vec<String>>>>>,
    /// The last unfiltered facet counts of each collection and the data version they were
    /// counted on, answered (marked stale) after a write until the map is warmed again (#438).
    previous: Mutex<HashMap<PreviousKey, (crate::ogc::DataVersion, serde_json::Value)>>,
    /// Computed facets that failed, for the data version they failed on.
    failed: Mutex<HashMap<FailedKey, HttpError>>,
    /// Instances of classes (#558).
    class_sizes: Mutex<ClassSizes>,
    /// The facet filters of the last tile requests, for the next tiles of the same query
    /// (#871), most recently made last.
    filters: Mutex<VecDeque<KeptFilters>>,
}

/// Tile requests whose facet filters [`TileCaches`] keeps.
const KEPT_FILTERS: usize = 16;

/// A tile request's facet filters by collection (only those with one), kept for the next
/// tiles of the same query (#871): building them for each tile took about 0.4 ms on RINF's 31
/// collections, a quarter of a light tile.
struct KeptFilters {
    /// The collections they were made from. Held weakly: while it is held, no other
    /// collections can be made at the same address.
    collections: std::sync::Weak<Vec<Collection>>,
    /// The answer's layer and parameters (`answer` of the tile request), and the collections
    /// shown at the tile's zoom.
    query: String,
    filters: Arc<HashMap<String, Filter>>,
}

impl Default for TileCaches {
    fn default() -> Self {
        Self {
            cache: Mutex::new(TileCache::new(CACHE_BYTES, CACHE_TILE_BYTES)),
            previews: Mutex::default(),
            warming: Arc::default(),
            building: Arc::default(),
            labelled: Mutex::default(),
            measured: Mutex::default(),
            unfiltered: Mutex::default(),
            undrawn: Mutex::default(),
            previous: Mutex::default(),
            failed: Mutex::default(),
            class_sizes: Mutex::default(),
            filters: Mutex::default(),
        }
    }
}

/// Layer tiles and gzipped answers, capped in bytes, evicted least recently used first (#595).
struct TileCache {
    max_bytes: usize,
    max_tile: usize,
    bytes: usize,
    /// Each tile with the stamp of its last use.
    tiles: HashMap<Key, (Arc<Vec<u8>>, u64)>,
    /// Keys in order of use, with the stamp of that use: an entry whose stamp is no longer its
    /// tile's was used again later, and is skipped (and dropped when the order is compacted).
    order: VecDeque<(Key, u64)>,
    stamp: u64,
}

impl TileCache {
    fn new(max_bytes: usize, max_tile: usize) -> Self {
        Self {
            max_bytes,
            max_tile,
            bytes: 0,
            tiles: HashMap::new(),
            order: VecDeque::new(),
            stamp: 0,
        }
    }

    /// The tile of `key`, now the most recently used.
    fn get(&mut self, key: &Key) -> Option<Arc<Vec<u8>>> {
        let (tile, stamp) = self.tiles.get_mut(key)?;
        let tile = Arc::clone(tile);
        self.stamp += 1;
        *stamp = self.stamp;
        self.order.push_back((key.clone(), self.stamp));
        self.compact();
        Some(tile)
    }

    fn insert(&mut self, key: Key, tile: Arc<Vec<u8>>) {
        let needed = cost(&key, &tile);
        if needed > self.max_tile || self.tiles.contains_key(&key) {
            return;
        }
        while self.bytes + needed > self.max_bytes {
            let Some((old, stamp)) = self.order.pop_front() else {
                break;
            };
            if self.tiles.get(&old).is_some_and(|(_, s)| *s == stamp)
                && let Some((t, _)) = self.tiles.remove(&old)
            {
                self.bytes -= cost(&old, &t);
            }
        }
        self.bytes += needed;
        self.stamp += 1;
        self.order.push_back((key.clone(), self.stamp));
        self.tiles.insert(key, (tile, self.stamp));
        self.compact();
    }

    /// Drops the order's entries of earlier uses once they outnumber the tiles.
    fn compact(&mut self) {
        if self.order.len() > 2 * self.tiles.len() + 1024 {
            let tiles = &self.tiles;
            self.order
                .retain(|(k, stamp)| tiles.get(k).is_some_and(|(_, s)| s == stamp));
        }
    }
}

impl TileCaches {
    /// The bytes these caches hold (#392): the kept tiles, the collections' unfiltered facet
    /// counts, with and without `measure=` (#627), and the labels of their values.
    pub(crate) fn bytes(&self) -> usize {
        let tiles: usize = lock(&self.cache)
            .tiles
            .iter()
            .map(|(k, (t, _))| cost(k, t))
            .sum();
        let counts = |m: &HashMap<UnfilteredKey, serde_json::Value>| -> usize {
            m.iter()
                .map(|(k, v)| KEY_BYTES + k.3.capacity() + crate::memory::json_bytes(v))
                .sum()
        };
        let unfiltered = counts(&lock(&self.unfiltered)) + counts(&lock(&self.measured));
        let undrawn: usize = lock(&self.undrawn)
            .iter()
            .map(|(k, v)| {
                KEY_BYTES
                    + k.3.capacity()
                    + v.as_ref().as_ref().map_or(0, |n| {
                        n.iter()
                            .map(|i| size_of::<String>() + i.capacity())
                            .sum::<usize>()
                    })
            })
            .sum();
        // A label: its IRI, its text and a map entry of both.
        const LABEL: usize = 2 * size_of::<String>() + size_of::<Option<String>>() + 16;
        let labels: usize = lock(&self.labelled)
            .iter()
            .map(|(k, m)| {
                KEY_BYTES
                    + k.3.capacity()
                    + m.iter()
                        .map(|(iri, l)| {
                            LABEL + iri.capacity() + l.as_ref().map_or(0, String::capacity)
                        })
                        .sum::<usize>()
            })
            .sum();
        tiles + unfiltered + undrawn + labels
    }

    /// Carries the default view's unfiltered tiles of `collection` kept for the data version
    /// `from` over to `now`, but for those that meet one of `changed`, the boxes (CRS84) of
    /// what the commits between changed in the collection (#596): those draw the same now.
    /// Called once its facet index is brought up to date for `now`, which tells what changed.
    /// The gzipped whole answers of the collection alone, with no parameters, go along: they
    /// hold that tile and nothing else. A filtered tile, a limited view's, and other answers
    /// are not carried: what they draw can depend on more than the collection's own features.
    /// Answers the collection's tiles carried.
    pub(crate) fn carry(
        &self,
        from: crate::ogc::DataVersion,
        now: crate::ogc::DataVersion,
        collection: &str,
        changed: &[geo::Rect<f64>],
    ) -> usize {
        let mut cache = lock(&self.cache);
        // The layer `all` is every collection's: its answers are not one collection's to carry.
        let answer = (collection != "all").then(|| format!("\u{0}answer:{collection}?"));
        let moving: Vec<Key> = cache
            .tiles
            .keys()
            .filter(|k| {
                k.1.is_none() && k.2 == from && (k.3 == collection || Some(&k.3) == answer.as_ref())
            })
            .filter(|k| {
                let tile = tile_rect(k.4, k.5, k.6);
                !changed.iter().any(|b| meets(b, &tile))
            })
            .cloned()
            .collect();
        for key in &moving {
            if let Some((tile, _)) = cache.tiles.remove(key) {
                cache.bytes -= cost(key, &tile);
                let mut carried = key.clone();
                carried.2 = now;
                cache.insert(carried, tile);
            }
        }
        moving.iter().filter(|k| k.3 == collection).count()
    }

    /// Drops the tiles of `collection` kept for `version`, filtered or not: drawn from a facet
    /// index that is forgotten, as the collection made again for `version` differs from the
    /// one it was made with (#870).
    pub(crate) fn forget_collection(&self, version: crate::ogc::DataVersion, collection: &str) {
        let mut cache = lock(&self.cache);
        let filtered = format!("{collection}?");
        let going: Vec<Key> = cache
            .tiles
            .keys()
            .filter(|k| k.2 == version && (k.3 == collection || k.3.starts_with(&filtered)))
            .cloned()
            .collect();
        for key in going {
            if let Some((tile, _)) = cache.tiles.remove(&key) {
                cache.bytes -= cost(&key, &tile);
            }
        }
    }

    /// Drops the computed facets of `collection` that failed on `version`, and the kept counts
    /// that hold a failure, for the view of `fingerprint`: called once its facet index is kept,
    /// which answers most of them in memory (#2193). A facet the index does not hold runs once
    /// more, and is remembered again when it fails.
    pub(crate) fn forget_failures(
        &self,
        fingerprint: Option<u64>,
        version: crate::ogc::DataVersion,
        collection: &str,
    ) {
        // `collection`, or that and a graph filter or a facet on lines of their own.
        let its = |name: &str| {
            name.strip_prefix(collection)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('\n'))
        };
        let of = |k: &UnfilteredKey| k.1 == fingerprint && k.2 == version && its(&k.3);
        lock(&self.failed).retain(|k, _| !of(k));
        lock(&self.unfiltered).retain(|k, counts| !of(k) || !has_failure(counts));
        lock(&self.previous).retain(|k, (v, counts)| {
            k.1 != fingerprint || *v != version || !its(&k.2) || !has_failure(counts)
        });
    }

    /// Drops the unfiltered counts kept for data versions before `than` (an older store
    /// generation, or the same with other shapes), which `previous` answers stale after a
    /// write: once the warm-up for `than` is over, a collection it could not count is counted
    /// on request (#511).
    pub(crate) fn forget_older(&self, than: crate::ogc::DataVersion) {
        lock(&self.previous).retain(|_, (v, _)| !older(*v, than));
    }

    /// Drops what [`TileCaches::bytes`] counts, under the dataset's memory quota (#583): the
    /// kept tiles, the unfiltered facet counts and the labels, made again on request.
    pub(crate) fn clear(&self) {
        {
            let mut cache = lock(&self.cache);
            cache.tiles.clear();
            cache.order.clear();
            cache.bytes = 0;
        }
        lock(&self.unfiltered).clear();
        lock(&self.undrawn).clear();
        lock(&self.measured).clear();
        lock(&self.labelled).clear();
        lock(&self.filters).clear();
    }
}

/// Whether a facet of the facet counts `counts` failed.
fn has_failure(counts: &serde_json::Value) -> bool {
    counts["facets"]
        .as_array()
        .is_some_and(|facets| facets.iter().any(|f| f.get("error").is_some()))
}

/// `m` locked, also when a thread panicked while holding it.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bytes a kept tile is counted for besides its own and its layer name's: the rest of its key
/// and the bookkeeping. So empty tiles, and filtered ones with long names, fill the cache too.
const KEY_BYTES: usize = 96;

fn cost(key: &Key, tile: &[u8]) -> usize {
    // The key is held twice: in the map and in the eviction order.
    tile.len() + 2 * key.3.len() + KEY_BYTES
}

/// Previews kept at most; the oldest goes first.
const MAX_PREVIEWS: usize = 64;
/// How long a preview lasts after it is made.
const PREVIEW_LIFE: Duration = Duration::from_secs(3600);
/// The most text of shapes one preview takes.
const MAX_PREVIEW_BYTES: usize = 4 << 20;

/// Proposed shapes to draw the map with, before they are promoted (#146).
struct Preview {
    /// The dataset it is of (`Entry::id`).
    dataset: u64,
    made: std::time::Instant,
    files: Vec<tripletrail::shapes::SetFile>,
    /// Its collections per caller (`View::fingerprint`; None for an unlimited one).
    seen: Mutex<HashMap<Option<u64>, Arc<Vec<Collection>>>>,
}

/// The previews made, oldest first, by id.
type Previews = VecDeque<(String, Arc<Preview>)>;

/// `POST /{ds}/tiles/preview`: keeps proposed shape files for an hour, so that the map can be
/// drawn with them in place of the dataset's own shapes (`/{ds}/tiles/preview/{id}/…`), and
/// answers `{id, style}`. The body is Turtle, or JSON `{"files": [{"name", "text"}]}`; files
/// that do not load are a 422, with what is wrong. Nothing of the dataset changes.
pub(crate) fn make_preview(
    state: &State,
    entry: &Entry,
    body: &str,
    json: bool,
    base: &str,
    view: &View,
) -> Result<Reply, HttpError> {
    use tripletrail::shapes::SetFile;
    if body.len() > MAX_PREVIEW_BYTES {
        return Err(HttpError(
            413,
            format!("A preview takes at most {MAX_PREVIEW_BYTES} bytes of shapes"),
        ));
    }
    let files = if json {
        let v: serde_json::Value = serde_json::from_str(body)
            .map_err(|e| HttpError::bad_request(format!("The body is not JSON: {e}")))?;
        let list = v
            .get("files")
            .and_then(|f| f.as_array())
            .ok_or_else(|| HttpError::bad_request("The body has no files"))?;
        list.iter()
            .map(|f| {
                let text = |k: &str| f.get(k).and_then(|t| t.as_str()).map(str::to_owned);
                Ok(SetFile {
                    name: text("name").unwrap_or_else(|| "preview.ttl".to_owned()),
                    text: text("text")
                        .ok_or_else(|| HttpError::bad_request("A file has no text"))?,
                })
            })
            .collect::<Result<Vec<_>, HttpError>>()?
    } else {
        vec![SetFile {
            name: "preview.ttl".to_owned(),
            text: body.to_owned(),
        }]
    };
    // Made now, so that errors in the files answer this request.
    let collections = crate::ogc::preview_collections(state, entry, Reader::Map, &files, view)?;
    let id = {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| HttpError(500, e.to_string()))?;
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let preview = Preview {
        dataset: entry.id,
        made: std::time::Instant::now(),
        files,
        seen: Mutex::new(HashMap::from([(view.fingerprint(), collections)])),
    };
    {
        let mut kept = entry
            .map
            .tiles
            .previews
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        kept.retain(|(_, p)| p.made.elapsed() < PREVIEW_LIFE);
        while kept.len() >= MAX_PREVIEWS {
            kept.pop_front();
        }
        kept.push_back((id.clone(), Arc::new(preview)));
    }
    let body = serde_json::json!({
        "id": id,
        "style": format!("{base}/preview/{id}/style.json"),
    });
    let mut reply = Reply::bytes(201, "application/json", body.to_string().into_bytes());
    reply.headers.push(("Cache-Control", "no-store".to_owned()));
    Ok(reply)
}

/// The collections of preview `id` of `entry` for this caller.
fn preview(
    state: &State,
    entry: &Entry,
    id: &str,
    view: &View,
) -> Result<Arc<Vec<Collection>>, HttpError> {
    let found = entry
        .map
        .tiles
        .previews
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(k, p)| k == id && p.dataset == entry.id && p.made.elapsed() < PREVIEW_LIFE)
        .map(|(_, p)| Arc::clone(p))
        .ok_or_else(|| HttpError(404, "No such preview: it may have expired".to_owned()))?;
    let fingerprint = view.fingerprint();
    if let Some(c) = found
        .seen
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&fingerprint)
    {
        return Ok(Arc::clone(c));
    }
    let made = crate::ogc::preview_collections(state, entry, Reader::Map, &found.files, view)?;
    let mut seen = found.seen.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < 16 {
        seen.insert(fingerprint, Arc::clone(&made));
    }
    Ok(made)
}

/// The shape files of preview `id` of `entry`, for the other readers (`preview=` on a
/// describe page).
pub(crate) fn preview_files(
    entry: &Entry,
    id: &str,
) -> Result<Vec<tripletrail::shapes::SetFile>, HttpError> {
    entry
        .map
        .tiles
        .previews
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(k, p)| k == id && p.dataset == entry.id && p.made.elapsed() < PREVIEW_LIFE)
        .map(|(_, p)| p.files.clone())
        .ok_or_else(|| HttpError(404, "No such preview: it may have expired".to_owned()))
}

/// The longest a dataset's warm-up may take ([`warm`]), whatever the timeouts.
pub(crate) const WARM_UP_LIMIT: Duration = Duration::from_secs(300);

/// What [`warm`] did.
pub(crate) struct Warmed {
    /// The map's collections.
    pub(crate) collections: usize,
    /// Those whose facets were counted, or failed (`id: error`, a facet query that timed out,
    /// say), or were left when the warm-up's time ran out.
    pub(crate) counted: usize,
    pub(crate) failed: Vec<String>,
    pub(crate) left: Vec<String>,
    /// The named graphs whose facets were counted for every collection (#478), and those the
    /// dataset has, or 0 when it has more than [`WARM_GRAPHS`].
    pub(crate) graphs: usize,
    pub(crate) of_graphs: usize,
    /// The collections whose facet values were read into memory (#483).
    pub(crate) indexed: usize,
    /// The collections whose facet index the warm-up's time ran out before, or whose boxes
    /// it did (#643): made in the background after it ([`index_later`]).
    pub(crate) unindexed: Vec<String>,
    /// The collections whose facet index holds no boxes though none of its time ran out: their
    /// geometries are not all in CRS84 (#887). Their box filters and tiles take a query each.
    pub(crate) boxless: Vec<String>,
    /// Those of them brought up to date from the index before a write (#508).
    pub(crate) updated: usize,
    /// The kept tiles of those that the write left as they were, kept for the new data (#596).
    pub(crate) carried: usize,
}

/// Named graphs a dataset has at most for the warm-up to count the facets of each (#478).
const WARM_GRAPHS: usize = 32;

/// Makes the map's collections and the unfiltered facets of each ahead of the first visitor
/// (#92): the profile behind the collections and the first facet queries take seconds to
/// minutes on a large dataset, which the first map request would otherwise wait for. Their
/// results stay in the collection and result caches, as a request's would. Each facet query
/// gets the dataset's timeout, as a map request does, and the whole warm-up at most `within`:
/// the collections left when it is over are made by the first request that needs them.
///
/// Once it is over, done, failed or out of time, what is kept of the data before the one it
/// was for is dropped (#511): the facet indexes and unfiltered counts that answer stale after
/// a write until the warm-up makes them again. A collection it could not make them for is then
/// counted on the data as it is (slow, but current), not answered stale for ever, and the
/// indexes of collections the shapes no longer have give their memory back.
pub(crate) fn warm(state: &State, entry: &Entry, within: Duration) -> Result<Warmed, HttpError> {
    let Some(started) = data_version(state, entry) else {
        return Err(HttpError(
            400,
            "its store keeps no map caches (only TripleTrail's store does)".to_owned(),
        ));
    };
    let warmed = warm_caches(state, entry, within);
    entry.map.on_new_version(started);
    warmed
}

/// The work of [`warm`].
fn warm_caches(state: &State, entry: &Entry, within: Duration) -> Result<Warmed, HttpError> {
    facet_budget(state, entry);
    let mut deadline = std::time::Instant::now() + within;
    let limit = crate::limits::Limits::of(state, &entry.name).timeout(None);
    let mut out = Warmed {
        collections: 0,
        counted: 0,
        failed: Vec::new(),
        left: Vec::new(),
        graphs: 0,
        of_graphs: 0,
        indexed: 0,
        unindexed: Vec::new(),
        boxless: Vec::new(),
        updated: 0,
        carried: 0,
    };
    // After a write, first each collection's facet index brought up to date from the one
    // before it (#508), with the collections the map shows until new ones are made (90 s on
    // RINF's eight countries): a new box's facets are then fresh within seconds of a write,
    // where the whole index below comes after the counts (minutes on RINF).
    let mut early: Vec<(String, String)> = Vec::new();
    if let Some(now) = data_version(state, entry)
        && let Some((made_for, kept)) = crate::ogc::kept_collections(entry, Reader::Map)
        && made_for.1 == now.1
        && made_for.0 < now.0
    {
        let updated = update_indexes(entry, &kept, now, deadline, limit, &mut out);
        early = kept
            .iter()
            .filter(|c| updated.contains(&c.id))
            .map(|c| (c.id.clone(), crate::facet_index::signature(c)))
            .collect();
    }
    // Made for the data as it is now, not the ones from before a write that requests answer
    // while new ones are made in the background: the counts are kept for their version.
    let (collections, made_for) = crate::ogc::fresh_collections(state, entry, Reader::Map)?;
    // The OGC API's collections are made from the same profile: cheap once it is cached.
    crate::ogc::fresh_collections(state, entry, Reader::OgcFeatures)?;
    let version = made_for.filter(|v| Some(*v) == data_version(state, entry));
    let none = Params(Vec::new());
    out.collections = collections.len();
    // Those brought up to date early from the collections before the write, which must be
    // those made now.
    for (id, signature) in &early {
        if let Some(version) = version
            && collections
                .iter()
                .find(|c| &c.id == id)
                .is_none_or(|c| crate::facet_index::signature(c) != *signature)
        {
            crate::facet_index::forget(entry, &View::default(), version, id);
            // With the tiles drawn from it while the collections were made (#870).
            entry.map.tiles.forget_collection(version, id);
            out.updated -= 1;
            out.indexed -= 1;
        }
    }
    // Then the others, from the collections made now.
    if let Some(version) = version {
        update_indexes(entry, &collections, version, deadline, limit, &mut out);
    }
    // After a start, the indexes of the collections a first screen of the whole network draws
    // (`tts:minZoom` up to FIRST_ZOOM, or none), lowest zoom first, before the counts below
    // (#870): until each is made, every tile of it takes a query. For at most FIRST_LIMIT, as
    // shapes with no `tts:minZoom` put every collection here, and the time it takes is added
    // to the deadline, so the counts keep theirs.
    if let Some(version) = version {
        let started = std::time::Instant::now();
        let mut first: Vec<&Collection> = collections
            .iter()
            .filter(|c| c.min_zoom.unwrap_or(0) <= FIRST_ZOOM)
            .filter(|c| !crate::facet_index::has(entry, &View::default(), version, &c.id))
            .collect();
        first.sort_by_key(|c| c.min_zoom.unwrap_or(0));
        for c in &first {
            if started.elapsed() >= FIRST_LIMIT
                || !make_index(entry, c, version, deadline, limit, &mut out)
            {
                break;
            }
        }
        if !first.is_empty() {
            // Those a tile asked for meanwhile were made by its request: count them too.
            let ready = first
                .iter()
                .filter(|c| crate::facet_index::has(entry, &View::default(), version, &c.id))
                .count();
            let rest = if ready < first.len() {
                ", the others after the facet counts"
            } else {
                ""
            };
            eprintln!(
                "{}: map tiles up to zoom {FIRST_ZOOM} drawn from facet indexes: {} of {} \
                 collections ready in {:.1} s{rest}",
                entry.name,
                ready,
                first.len(),
                started.elapsed().as_secs_f64()
            );
        }
        deadline += started.elapsed();
    }
    // The boxes of the lines that collections draw between two ends, read in the background
    // while the facets are counted and waited for below: a window's first request would
    // otherwise make every line (#479).
    for c in collections.iter() {
        c.geometry
            .read_line_boxes(entry, &View::default(), std::time::Instant::now());
    }
    #[cfg(test)]
    warmed_step(entry, "(counts)");
    for c in collections.iter() {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            out.left.push(c.id.clone());
            continue;
        }
        let timeout = Some(limit.map_or(left, |t| t.min(left)));
        match facet_counts(
            entry,
            c,
            &collections,
            &none,
            timeout,
            &View::default(),
            version,
            None,
            true,
        ) {
            Ok(_) => out.counted += 1,
            Err(e) => out.failed.push(format!("{}: {}", c.id, e.1)),
        }
    }
    for c in collections.iter() {
        c.geometry
            .read_line_boxes(entry, &View::default(), deadline);
    }
    // The search box's full-text index, built by the first search (7 s on RINF's eight
    // countries): built here, so no reader waits for it.
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    if !left.is_zero() {
        let timeout = Some(limit.map_or(left, |t| t.min(left)));
        if let Err(e) = search(entry, &collections, "a", timeout, &View::default()) {
            out.failed.push(format!("search: {}", e.1));
        }
    }
    // The OGC API's unfiltered counts, its items pages' `numberMatched` (#317).
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    if !left.is_zero() {
        let timeout = Some(limit.map_or(left, |t| t.min(left)));
        out.failed
            .extend(crate::ogc::count_features(state, entry, timeout));
    }
    // The search's class counts, the Records page's and the search builder's (#577).
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    if !left.is_zero() {
        let timeout = limit.map_or(left, |t| t.min(left));
        if let Err(e) = crate::rest::search::count_classes(state, entry, timeout) {
            out.failed.push(format!("class counts: {e}"));
        }
    }
    // Then each named graph's facets, as `graph=` asks for them (#478), when the dataset has
    // few graphs: kept as the unfiltered counts are, until the next write. Counting them on
    // request took 4 to 9 s for the 31 collections of one of RINF's countries.
    let mut graphs: Vec<String> = entry
        .engine
        .store()
        .named_graphs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|g| match g {
            tripletrail::oxigraph::model::NamedOrBlankNode::NamedNode(n) => Some(n.into_string()),
            _ => None,
        })
        .collect();
    graphs.sort_unstable();
    // In a time of their own, after the rest: the first visitor's map comes first.
    let deadline = std::time::Instant::now() + within;
    // Each collection's facet values in memory (#483), which a box's facets (and a graph's,
    // below) count in, rather than a query per facet.
    if let Some(version) = version {
        let view = View::default();
        // Those drawn at the lowest zooms first, then by name (#870): a collection a tile
        // asked for meanwhile is made by [`index_later`], one build at a time with these.
        let mut order: Vec<&Collection> = collections.iter().collect();
        order.sort_by_key(|c| c.min_zoom.unwrap_or(0));
        for c in order {
            if !make_index(entry, c, version, deadline, limit, &mut out) {
                break;
            }
        }
        // Those the time ran out before (the last of RINF's 31 collections on its 101
        // graphs, #643): left, their tiles would be read with a query each until the next
        // write.
        out.unindexed.extend(
            collections
                .iter()
                .filter(|c| !crate::facet_index::has(entry, &view, version, &c.id))
                .filter(|c| !crate::facet_index::too_large_for(entry, &view, &c.id))
                .map(|c| c.id.clone()),
        );
    }
    if graphs.len() <= WARM_GRAPHS {
        out.of_graphs = graphs.len();
        'graphs: for g in &graphs {
            let scope = Params(vec![("graph".to_owned(), g.clone())]);
            for c in collections.iter() {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    break 'graphs;
                }
                let timeout = Some(limit.map_or(left, |t| t.min(left)));
                if let Err(e) = facet_counts(
                    entry,
                    c,
                    &collections,
                    &scope,
                    timeout,
                    &View::default(),
                    version,
                    None,
                    true,
                ) {
                    out.failed.push(format!("{} in {g}: {}", c.id, e.1));
                }
            }
            out.graphs += 1;
        }
    }
    Ok(out)
}

/// Brings the facet index of each of `collections` without one for `version` up to date from
/// the one before it (#508), within `deadline`. Answers the collections updated.
fn update_indexes(
    entry: &Entry,
    collections: &[Collection],
    version: crate::ogc::DataVersion,
    deadline: std::time::Instant,
    limit: Option<Duration>,
    out: &mut Warmed,
) -> Vec<String> {
    let view = View::default();
    let mut updated = Vec::new();
    for c in collections {
        if crate::facet_index::has(entry, &view, version, &c.id) {
            continue;
        }
        let Some((from, before)) = crate::facet_index::before(entry, &view, version, &c.id) else {
            continue;
        };
        let timeout = || {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            (!left.is_zero()).then(|| limit.map_or(left, |t| t.min(left)))
        };
        let Some(_making) = crate::facet_index::to_make(entry, &view, version, &c.id, timeout)
        else {
            continue;
        };
        match view.step("facet index build", || {
            crate::facet_index::update(entry, c, &before, from, version, timeout, &view)
        }) {
            Ok(Some((index, changed))) => {
                crate::facet_index::keep(entry, &view, version, &c.id, index);
                // The tiles away from what changed stay (#596); the others are made again.
                if let Some(changed) = changed {
                    out.carried += entry.map.tiles.carry(from, version, &c.id, &changed);
                }
                out.indexed += 1;
                out.updated += 1;
                updated.push(c.id.clone());
            }
            Ok(None) => {}
            Err(e) => out.failed.push(format!("{} values: {}", c.id, e.1)),
        }
    }
    updated
}

/// Makes the facet index of `collection` for `version` in the warm-up, unless it has one, within
/// `deadline`. False once the time is out.
fn make_index(
    entry: &Entry,
    collection: &Collection,
    version: crate::ogc::DataVersion,
    deadline: std::time::Instant,
    limit: Option<Duration>,
    out: &mut Warmed,
) -> bool {
    let view = View::default();
    if crate::facet_index::has(entry, &view, version, &collection.id) {
        return true;
    }
    let timeout = || {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        (!left.is_zero()).then(|| limit.map_or(left, |t| t.min(left)))
    };
    if timeout().is_none() {
        return false;
    }
    // Not while a request makes it (#628): its index is then kept, or made here after.
    let Some(_making) = crate::facet_index::to_make(entry, &view, version, &collection.id, timeout)
    else {
        return true;
    };
    #[cfg(test)]
    warmed_step(entry, &collection.id);
    match view.step("facet index build", || {
        crate::facet_index::make(entry, collection, timeout, &view)
    }) {
        Ok(index) => {
            if index.boxes_cut() {
                out.unindexed.push(collection.id.clone());
            } else if !index.has_boxes() {
                out.boxless.push(collection.id.clone());
            }
            crate::facet_index::keep(entry, &view, version, &collection.id, index);
            out.indexed += 1;
        }
        Err(e) => out
            .failed
            .push(format!("{} values: {}", collection.id, e.1)),
    }
    true
}

/// The steps of each dataset's warm-ups, for the tests: the collections whose facet index it
/// made, and `(counts)` where it starts counting facets.
#[cfg(test)]
static WARM_STEPS: LazyLock<Mutex<HashMap<u64, Vec<String>>>> = LazyLock::new(Default::default);

#[cfg(test)]
fn warmed_step(entry: &Entry, step: &str) {
    lock(&WARM_STEPS)
        .entry(entry.id)
        .or_default()
        .push(step.to_owned());
}

/// The highest zoom whose collections the warm-up makes the facet indexes of before it counts
/// any facet (#870): a first screen of the whole network is then drawn from them, with no
/// query, minutes before the warm-up ends.
const FIRST_ZOOM: u32 = 5;

/// The time after which the warm-up starts no more of those first indexes (#870); one it has
/// started is finished. The rest are made after the counts, with the others.
const FIRST_LIMIT: Duration = Duration::from_secs(60);

/// The right to warm the map of one dataset again, held while it is warmed: two warm-ups of
/// the same data at once count everything twice and slow each other and the requests down,
/// and their computed facets then fail on their time limit (#476).
pub(crate) struct WarmSlot(Arc<std::sync::atomic::AtomicBool>);

impl Drop for WarmSlot {
    // Done, failed or panicked, the warm-up is over: a dataset left behind would never be
    // warmed this way again.
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// The [`WarmSlot`] of the dataset of `entry`, or `None` while another warm-up of it runs.
pub(crate) fn warm_slot(entry: &Entry) -> Option<WarmSlot> {
    let warming = &entry.map.tiles.warming;
    let taken = warming
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_ok();
    taken.then(|| WarmSlot(Arc::clone(warming)))
}

/// Warms the map of `entry` again in a thread of its own, unless a warm-up of it runs already
/// (#438): called when a request was answered stale counts, so that the next request after the
/// warm-up is answered the counts of the data as it is now.
fn warm_in_background(state: &Arc<State>, entry: &Arc<Entry>) {
    let Some(slot) = warm_slot(entry) else {
        return;
    };
    let (state, entry) = (Arc::clone(state), Arc::clone(entry));
    std::thread::spawn(move || {
        let _slot = slot;
        let _ = warm(&state, &entry, WARM_UP_LIMIT);
    });
}

/// The longest the background may take to make one collection's facet index
/// ([`index_later`]).
const INDEX_LATER_LIMIT: Duration = Duration::from_secs(600);

/// A collection's facet index to make in the background, for its data version.
struct IndexJob {
    state: Arc<State>,
    entry: Arc<Entry>,
    collection: Collection,
    version: crate::ogc::DataVersion,
}

/// The facet indexes asked of [`index_later`] (dataset, data version, collection), those
/// waiting, and whether a thread makes them. A waiting job keeps its dataset's [`Entry`]
/// alive, also after the dataset is removed, until the thread comes to it (and does nothing,
/// its data version being gone).
#[derive(Default)]
struct IndexQueue {
    asked: HashSet<(u64, crate::ogc::DataVersion, String)>,
    jobs: VecDeque<IndexJob>,
    running: bool,
}

static INDEX_QUEUE: LazyLock<Mutex<IndexQueue>> =
    LazyLock::new(|| Mutex::new(IndexQueue::default()));

/// Makes the facet index of `collection` for the data version `version` in the background,
/// once per version, for the whole view, as the warm-up makes it (#643): the warm-up's time
/// ran out before it, or before its boxes, and a tile asked for it. Without it each of the
/// collection's tiles is read with a query, which takes seconds, empty or not, for a
/// collection whose geometry is links away (RINF's tunnels, on all 101 graphs). One thread
/// makes them one at a time, in the order asked, each in at most [`INDEX_LATER_LIMIT`].
pub(crate) fn index_later(
    state: &Arc<State>,
    entry: &Arc<Entry>,
    collection: &Collection,
    version: crate::ogc::DataVersion,
) {
    let mut queue = lock(&INDEX_QUEUE);
    queue
        .asked
        .retain(|(id, v, _)| *id != entry.id || !older(*v, version));
    if !queue
        .asked
        .insert((entry.id, version, collection.id.clone()))
    {
        return;
    }
    queue.jobs.push_back(IndexJob {
        state: Arc::clone(state),
        entry: Arc::clone(entry),
        collection: collection.clone(),
        version,
    });
    if !queue.running {
        queue.running = true;
        std::thread::spawn(index_jobs);
    }
}

/// [`index_later`] for the collections `ids` of the map of `entry` as it is now.
pub(crate) fn index_later_all(state: &Arc<State>, entry: &Arc<Entry>, ids: &[String]) {
    let Ok((collections, Some(version))) = collections_for(state, entry, Reader::Map) else {
        return;
    };
    for c in collections.iter().filter(|c| ids.contains(&c.id)) {
        index_later(state, entry, c, version);
    }
}

/// The thread of [`index_later`]: makes the indexes asked until none waits.
fn index_jobs() {
    struct Running;
    impl Drop for Running {
        fn drop(&mut self) {
            // A panic ends the thread: the next job asked starts another.
            if std::thread::panicking() {
                lock(&INDEX_QUEUE).running = false;
            }
        }
    }
    let _running = Running;
    loop {
        let job = {
            let mut queue = lock(&INDEX_QUEUE);
            match queue.jobs.pop_front() {
                Some(job) => job,
                None => {
                    queue.running = false;
                    return;
                }
            }
        };
        index_job(&job);
    }
}

/// One job of [`index_jobs`]: nothing when the data changed since it was asked (the warm-up
/// after the write makes the index), or the index draws already.
fn index_job(job: &IndexJob) {
    let IndexJob {
        state,
        entry,
        collection,
        version,
    } = job;
    facet_budget(state, entry);
    let view = View::default();
    let current = || data_version(state, entry) == Some(*version);
    let drawn = || {
        crate::facet_index::of(entry, &view, *version, &collection.id)
            .is_some_and(|i| !i.boxes_cut())
    };
    let started = std::time::Instant::now();
    // Its own time, not the dataset's timeout for a request: the warm-up's ran out. None once
    // a write overtook it, so that it stops at its next query.
    let deadline = started + INDEX_LATER_LIMIT;
    let timeout = || {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        (!left.is_zero() && current()).then_some(left)
    };
    // Not while a request or the warm-up makes it (#628): once the build is this one's, the
    // index it waited for may draw already.
    let _making = loop {
        if !current() || drawn() {
            return;
        }
        let Some(wait) = timeout() else {
            return;
        };
        if let Some(mine) = crate::facet_index::making(entry, &view, &collection.id, wait) {
            if drawn() {
                return;
            }
            break mine;
        }
    };
    match view.step("facet index build", || {
        crate::facet_index::make(entry, collection, timeout, &view)
    }) {
        Ok(index) if current() => {
            let cut = index.boxes_cut();
            crate::facet_index::keep(entry, &view, *version, &collection.id, index);
            eprintln!(
                "{}: facet index of {} made in {:.1} s{}",
                entry.name,
                collection.id,
                started.elapsed().as_secs_f64(),
                if cut {
                    format!(
                        ", without its boxes (out of time, {} s): its tiles are read with a \
                         query each",
                        INDEX_LATER_LIMIT.as_secs()
                    )
                } else {
                    String::new()
                }
            );
        }
        Ok(_) => {}
        Err(e) => eprintln!(
            "{}: facet index of {} not made: {}",
            entry.name, collection.id, e.1
        ),
    }
}

/// Whether `id` has the form of a preview's id (128 random bits in hex).
fn is_preview_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Answers `GET /{ds}/tiles/{rest}`; `base` is the absolute URL of `/{ds}/tiles`.
/// `/{ds}/tiles/preview/{id}/{rest}` answers the same with a preview's shapes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn route(
    state: &Arc<State>,
    request: &tiny_http::Request,
    entry: &Arc<Entry>,
    rest: &[&str],
    params: &Params,
    base: &str,
    timeout: Option<Duration>,
    view: &View,
    lang: &str,
    anonymous: bool,
) -> Result<Reply, HttpError> {
    let (rest, previewed, base) = match rest {
        // A preview's id is 32 hex digits, which no tile's zoom is: a collection whose id is
        // "preview" keeps its tiles at preview/{z}/{x}/{y}.
        ["preview", id, more @ ..] if is_preview_id(id) => (
            more,
            Some(preview(state, entry, id, view)?),
            format!("{base}/preview/{id}"),
        ),
        _ => (rest, None, base.to_owned()),
    };
    // A shapes profile (#1367): the collections of its shapes, kept apart from the
    // dataset's own, and like a preview's, nothing made from them is kept.
    let profiles = match previewed {
        Some(_) => Vec::new(),
        None => crate::shapes::asked(state, entry, params, view)?,
    };
    // When each of the profile's collections reads the same as the dataset's own, those serve
    // it, with their indexes and kept tiles (#1406); else the profile's are read on their own.
    let shared = match (&previewed, profiles.is_empty()) {
        (None, false) => crate::ogc::shared_profile(state, entry, &profiles, view)?,
        _ => None,
    };
    let previewed = match previewed {
        Some(p) => Some(p),
        None if profiles.is_empty() || shared.is_some() => None,
        None => Some(crate::ogc::profile_collections(
            state, entry, &profiles, view,
        )?),
    };
    let base = base.as_str();
    // The collections this caller sees, and the data version they were made for (None for a
    // preview, whose tiles are not kept).
    let shown = || -> Result<(Arc<Vec<Collection>>, Option<crate::ogc::DataVersion>), HttpError> {
        match (&previewed, &shared) {
            (Some(c), _) => Ok((Arc::clone(c), None)),
            (None, Some((c, made_for))) => Ok((Arc::clone(c), *made_for)),
            (None, None) => {
                let (collections, made_for) = collections_for(state, entry, Reader::Map)?;
                let collections = visible(state, entry, Reader::Map, &collections, made_for, view)?;
                Ok((collections, made_for))
            }
        }
    };
    if rest == ["style.json"] {
        let (collections, _) = shown()?;
        let basemap = state.options.map_tiles.as_deref().map(|t| {
            (
                t,
                state.options.map_attribution.as_deref().unwrap_or_default(),
            )
        });
        // The tile URLs name the data they show (#869), but a preview's: its tiles are not
        // kept.
        let token = tile_version(state, entry).filter(|_| previewed.is_none());
        let mut style = style(&entry.name, &collections, base, basemap, token.as_deref());
        // The map page tells an empty map of a dataset that shows only the classes with
        // shapes (#1481) from one without geometry.
        if !crate::shapes::shows_generated(state, entry) {
            style["metadata"]["tripletrail:generatedShapes"] = false.into();
        }
        // The tiles of a profile are drawn with its shapes.
        if !profiles.is_empty() {
            let query: String = profiles
                .iter()
                .map(|p| {
                    format!(
                        "profile={}",
                        form_urlencoded::byte_serialize(p.as_str().as_bytes()).collect::<String>()
                    )
                })
                .collect::<Vec<_>>()
                .join("&");
            let query = match &token {
                Some(v) => format!("{TILE_VERSION_KEY}={v}&{query}"),
                None => query,
            };
            style["sources"]["tripletrail"]["tiles"] =
                serde_json::json!([format!("{base}/all/{{z}}/{{x}}/{{y}}.mvt?{query}")]);
        }
        style["metadata"]["tripletrail:basemaps"] = basemaps(
            state.options.map_tiles.as_deref(),
            state.options.map_attribution.as_deref(),
            &state.options.map_basemaps,
        );
        // The data the map shows, for citing it (#37): the store's write generation, and the
        // version of the dataset's own shapes when it has some.
        if let Some(shown) = shown_data_version(state, entry) {
            style["metadata"]["tripletrail:dataVersion"] = shown.into();
        }
        // What the ids of the OGC API's items are relative to (`--base-iri`), so that the map
        // page can give a feature's IRI from its id (#1635).
        if let Some(base) = crate::ogc::id_base(state, entry) {
            style["metadata"]["tripletrail:idBase"] = base.into();
        }
        // The data its tiles show, as their URLs name it (#869).
        if let Some(token) = token {
            style["metadata"]["tripletrail:tileVersion"] = token.into();
        }
        let mut reply = Reply::bytes(200, "application/json", style.to_string().into_bytes());
        reply.headers.push(("Cache-Control", "no-cache".to_owned()));
        with_tile_version(&mut reply, state, entry);
        return Ok(reply);
    }
    if rest == ["version"] {
        return Ok(version_reply(state, entry, request, view));
    }
    if rest == ["search"] {
        let (collections, _) = shown()?;
        let q = params.get("q").unwrap_or_default();
        let found = search(entry, &collections, q, timeout, view)?;
        let mut reply = Reply::bytes(200, "application/json", found.to_string().into_bytes());
        reply.headers.push(("Cache-Control", "no-cache".to_owned()));
        with_tile_version(&mut reply, state, entry);
        return Ok(reply);
    }
    if rest == ["facets"] {
        // Several collections in one request (#92): each one's counts, and the facets they
        // share summed over them.
        let (collections, made_for) = shown()?;
        let now = data_version(state, entry);
        let version = made_for.filter(|v| Some(*v) == now);
        // A preview's counts are never kept, so never stale either.
        let stale_for = now.filter(|_| previewed.is_none());
        let mut chosen: Vec<&Collection> = Vec::new();
        for (k, id) in &params.0 {
            if k != "collection" {
                continue;
            }
            let c = collections
                .iter()
                .find(|c| c.id == *id)
                .ok_or_else(|| HttpError(404, format!("No collection {id}")))?;
            if !chosen.iter().any(|x| x.id == c.id) {
                chosen.push(c);
            }
        }
        if chosen.is_empty() {
            return Err(HttpError::bad_request(
                "Name the collections: collection=ID, repeated",
            ));
        }
        if chosen.len() > MAX_FACET_COLLECTIONS {
            return Err(HttpError::bad_request(format!(
                "More than {MAX_FACET_COLLECTIONS} collections"
            )));
        }
        // One deadline for the whole request, not a timeout per collection.
        let deadline = timeout.map(|t| std::time::Instant::now() + t);
        // The collections on as many threads as tiles use (#483): with their facets counted
        // in memory, what is left of each is its features' query, 0.1 to 0.3 s for a box.
        let next = std::sync::atomic::AtomicUsize::new(0);
        let slots: Vec<Mutex<Option<Result<serde_json::Value, HttpError>>>> =
            chosen.iter().map(|_| Mutex::new(None)).collect();
        // The request's query memory, shared by the collections counted at once (#771).
        let whole = view;
        let view = &view.share(chosen.len().clamp(1, PARALLEL));
        let left = || match deadline {
            Some(d) => match d.checked_duration_since(std::time::Instant::now()) {
                Some(left) if !left.is_zero() => Ok(Some(left)),
                _ => Err(HttpError(503, crate::TIMED_OUT.to_owned())),
            },
            None => Ok(None),
        };
        std::thread::scope(|scope| {
            for _ in 0..chosen.len().clamp(1, PARALLEL) {
                scope.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(c) = chosen.get(i) else {
                            break;
                        };
                        let result = left().and_then(|left| {
                            facet_counts(
                                entry,
                                c,
                                &collections,
                                params,
                                left,
                                view,
                                version,
                                stale_for,
                                false,
                            )
                        });
                        // A collection whose share of the query memory is too small is counted
                        // again below, alone (#994): the others go on.
                        let failed = result.as_ref().is_err_and(|e| !out_of_memory(e));
                        *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                        if failed {
                            // The others stop at their next collection.
                            next.store(chosen.len(), std::sync::atomic::Ordering::Relaxed);
                            break;
                        }
                    }
                });
            }
        });
        let mut each = Vec::with_capacity(chosen.len());
        for (slot, c) in slots.into_iter().zip(&chosen) {
            match slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
                // Too large for its share (#994): counted alone, with the request's whole query
                // memory, once the others are done; still too large, it is marked, not counted,
                // rather than fail the facets of every collection.
                Some(Err(e)) if out_of_memory(&e) && chosen.len() > 1 => {
                    let alone = left().and_then(|left| {
                        facet_counts(
                            entry,
                            c,
                            &collections,
                            params,
                            left,
                            whole,
                            version,
                            stale_for,
                            false,
                        )
                    });
                    match alone {
                        // Or past the request's deadline, which the retry may run into. A search
                        // too broad for the whole query memory is the 400 it is alone: more or
                        // longer words answer it.
                        Err(e) if e.0 == 503 => each.push(uncounted(c, &e)),
                        alone => each.push(alone?),
                    }
                }
                // Alone already: marked as above.
                Some(Err(e)) if e.0 == 503 && out_of_memory(&e) => each.push(uncounted(c, &e)),
                Some(result) => each.push(result?),
                None => return Err(HttpError(503, crate::TIMED_OUT.to_owned())),
            }
        }
        // A stale answer takes the labels kept for the data the collections were made for
        // (#502): after a write, until they are made again, it is the counts of that version,
        // and looking every value's label up again took 0.55 s on RINF. A fresh one, which
        // the facet index brought up to date may give before that (#508), takes those of the
        // data as it is: a write can change a value's label.
        let now = data_version(state, entry);
        let (stale_ones, fresh_ones): (Vec<_>, Vec<_>) = each
            .into_iter()
            .enumerate()
            .partition(|(_, c)| c["stale"] == true);
        let mut each: Vec<(usize, serde_json::Value)> = Vec::with_capacity(chosen.len());
        for (part, version) in [(stale_ones, made_for), (fresh_ones, now)] {
            if part.is_empty() {
                continue;
            }
            let (at, mut answers): (Vec<usize>, Vec<serde_json::Value>) = part.into_iter().unzip();
            label_values(
                entry,
                &mut answers,
                lang,
                chosen.first().and_then(|c| c.label_strip.as_ref()),
                deadline.map(|d| d.saturating_duration_since(std::time::Instant::now())),
                view,
                version,
            )?;
            each.extend(at.into_iter().zip(answers));
        }
        each.sort_by_key(|(i, _)| *i);
        let mut each: Vec<serde_json::Value> = each.into_iter().map(|(_, c)| c).collect();
        name_facets(&mut each, &collections, lang);
        let stale = each.iter().any(|c| c["stale"] == true);
        let mut counts = combine_facets(each);
        if stale {
            counts["stale"] = true.into();
            warm_in_background(state, entry);
        }
        let mut reply = Reply::bytes(200, "application/json", counts.to_string().into_bytes());
        reply.headers.push(("Cache-Control", "no-cache".to_owned()));
        with_tile_version(&mut reply, state, entry);
        return Ok(reply);
    }
    if rest == ["features"] {
        let (collections, made_for) = shown()?;
        let now = data_version(state, entry);
        let version = made_for.filter(|v| Some(*v) == now);
        // As for the facets: a preview's list is never stale.
        let now = now.filter(|_| previewed.is_none());
        let list = features::list(
            entry,
            &collections,
            params,
            timeout,
            view,
            version,
            now,
            lang,
        )?;
        if list["stale"] == true {
            warm_in_background(state, entry);
        }
        let mut reply = Reply::bytes(200, "application/json", list.to_string().into_bytes());
        reply.headers.push(("Cache-Control", "no-cache".to_owned()));
        return Ok(reply);
    }
    if let ["iris", id] = rest {
        let (collections, _) = shown()?;
        let collection = collections
            .iter()
            .find(|c| c.id == *id)
            .ok_or_else(|| HttpError(404, format!("No collection {id}")))?;
        let found = iris_of_numbers(entry, collection, params, timeout, view)?;
        return Ok(Reply::bytes(
            200,
            "application/json",
            found.to_string().into_bytes(),
        ));
    }
    if let ["facets", id] = rest {
        let (collections, _) = shown()?;
        let collection = collections
            .iter()
            .find(|c| c.id == *id)
            .ok_or_else(|| HttpError(404, format!("No collection {id}")))?;
        let (_, made_for) = shown()?;
        let now = data_version(state, entry);
        let version = made_for.filter(|v| Some(*v) == now);
        let mut counts = facet_counts(
            entry,
            collection,
            &collections,
            params,
            timeout,
            view,
            version,
            now.filter(|_| previewed.is_none()),
            false,
        )?;
        let stale = counts["stale"] == true;
        if stale {
            warm_in_background(state, entry);
        }
        label_values(
            entry,
            std::slice::from_mut(&mut counts),
            lang,
            collection.label_strip.as_ref(),
            timeout,
            view,
            // As for several collections (#502, #508).
            if stale { made_for } else { now },
        )?;
        name_facets(std::slice::from_mut(&mut counts), &collections, lang);
        let mut reply = Reply::bytes(200, "application/json", counts.to_string().into_bytes());
        reply.headers.push(("Cache-Control", "no-cache".to_owned()));
        with_tile_version(&mut reply, state, entry);
        return Ok(reply);
    }
    let [layer, z, x, y] = rest else {
        return Err(HttpError(
            404,
            "Tiles are at /{ds}/tiles/{collection|all}/{z}/{x}/{y}.mvt".to_owned(),
        ));
    };
    let y = y.strip_suffix(".mvt").unwrap_or(y);
    let coordinate = |s: &str| s.parse::<u32>().ok();
    let (Some(z), Some(x), Some(y)) = (coordinate(z), coordinate(x), coordinate(y)) else {
        return Err(HttpError::bad_request("z, x and y must be whole numbers"));
    };
    if z > MAX_ZOOM || u64::from(x) >= 1 << z || u64::from(y) >= 1 << z {
        return Err(HttpError(404, format!("No tile {z}/{x}/{y}")));
    }
    // While the collections are made again after a write, the older ones answer: tiles made
    // from them are not kept (nor looked up), so none outlives them, and the write still
    // shows in the next tile.
    // A caller who may read only some graphs (#203) sees the collections with features in
    // them, and tiles of those graphs, kept apart from other callers' tiles.
    let (collections, made_for) = shown()?;
    let version = made_for.filter(|v| Some(*v) == data_version(state, entry));
    let grants = view.fingerprint();
    let (chosen, every_zoom) = if *layer == "all" {
        all_selection(&collections, params)?
    } else {
        let one = collections
            .iter()
            .find(|c| c.id == *layer)
            .ok_or_else(|| HttpError(404, format!("No collection {layer}")))?;
        (vec![one], Vec::new())
    };
    let shown: Vec<&Collection> = chosen
        .into_iter()
        .filter(|c| c.min_zoom.is_none_or(|min| z >= min) || every_zoom.contains(&c.id.as_str()))
        .collect();
    // The answer's tag (#595): of the data version, the caller's view, the layer, the tile and
    // every parameter, so it names one answer's bytes. None while the collections are made
    // again after a write, as the tiles are then not kept. A caller who reads only some graphs
    // or rows gets a tag of the answer's bytes instead, made once they are: the data version
    // would tell it when hidden data changed (#203).
    let answer = format!("\u{0}answer:{layer}?{}", canonical(params));
    // The facet filters are the same for every tile of a query, and kept for the next tiles (#871), unless
    // they read the tile or the data: an area joined within the tile, a box or words found
    // in the store's indexes; or a caller limited to some graphs or rows.
    let reused = grants.is_none()
        && ["area", "bbox", "q"]
            .iter()
            .all(|k| params.get(k).is_none());
    let query = reused.then(|| {
        let ids: Vec<&str> = shown.iter().map(|c| c.id.as_str()).collect();
        format!("{answer}\u{0}{}", ids.join("\u{0}"))
    });
    let building_tag = version.map(|v| answer_tag(entry, grants, v, &answer, z, x, y));
    let tag = building_tag.clone().filter(|_| grants.is_none());
    let matched = |tag: &str| {
        crate::request_header(request, "If-None-Match").is_some_and(|v| matches_tag(v, tag))
    };
    // Asked with the tile version of the data the answer is of (#869): of `version` itself,
    // so a write between the two can't name older tiles by a newer version.
    let current = version.is_some_and(|v| {
        params.get(TILE_VERSION_KEY) == Some(tile_version_of(state, entry, v).as_str())
    });
    let cache_control = |tagged: bool| {
        tile_cache_control(
            state.options.tile_max_age,
            tagged,
            current,
            anonymous,
            grants.is_some(),
        )
    };
    let mut headers = vec![("Cache-Control", cache_control(tag.is_some()))];
    let not_modified = |headers: Vec<(&'static str, String)>| {
        let mut reply = Reply::empty(304);
        reply.headers = headers;
        reply
    };
    if let Some(tag) = &tag {
        headers.push(("ETag", tag.clone()));
        if matched(tag) {
            return Ok(not_modified(headers));
        }
    }
    let gzip = crate::accepts_gzip(request);
    // The whole answer gzipped, kept under the tag's key.
    let answer_key = version.map(|v| (entry.id, grants, v, answer, z, x, y));
    let kept_gzipped = || {
        answer_key
            .as_ref()
            .filter(|_| gzip && tag.is_some())
            .and_then(|k| {
                entry
                    .map
                    .tiles
                    .cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(k)
            })
    };
    let reply_gzipped = |zipped: Arc<Vec<u8>>, headers: Vec<(&'static str, String)>| {
        let mut reply = Reply::bytes(200, MEDIA_TYPE, zipped.as_ref().clone());
        reply.headers = headers;
        reply.headers.push(("Content-Encoding", "gzip".to_owned()));
        reply
    };
    if let Some(zipped) = kept_gzipped() {
        return Ok(reply_gzipped(zipped, headers));
    }
    // One request makes an answer; others for it wait for that one, then take its tiles from
    // the cache (#595).
    let _building = match &building_tag {
        Some(tag) => {
            let building = Building::start(tag, timeout);
            if building.is_none()
                && let Some(zipped) = kept_gzipped()
            {
                return Ok(reply_gzipped(zipped, headers));
            }
            building
        }
        None => None,
    };
    // Facet filters of the collections, and with them the cache key's layer name: a bare
    // `{key}=value` on each collection with the facet, `all` tiles too, as `/tiles/features`
    // and the facets take it (#733).
    let kept = query.as_ref().and_then(|query| {
        lock(&entry.map.tiles.filters)
            .iter()
            .find(|k| {
                std::ptr::eq(k.collections.as_ptr(), Arc::as_ptr(&collections)) && k.query == *query
            })
            .map(|k| Arc::clone(&k.filters))
    });
    let filters: Arc<HashMap<String, Filter>> = match kept {
        Some(kept) => kept,
        None => {
            let mut filters = HashMap::new();
            // An area of another layer is joined only within the tile.
            let window = tile_window(z, x, y);
            for c in &shown {
                let scope = scope_filter(
                    entry,
                    view,
                    c,
                    &collections,
                    Some(&window),
                    params,
                    false,
                    timeout,
                )?;
                let filter = facet_filter(c, params, true, None, &scope)?;
                if !filter.sparql.is_empty() || filter.color.is_some() || !filter.props.is_empty() {
                    filters.insert(c.id.clone(), filter);
                }
            }
            let filters = Arc::new(filters);
            if let Some(query) = query {
                let mut kept = lock(&entry.map.tiles.filters);
                if kept.len() == KEPT_FILTERS {
                    kept.pop_front();
                }
                kept.push_back(KeptFilters {
                    collections: Arc::downgrade(&collections),
                    query,
                    filters: Arc::clone(&filters),
                });
            }
            filters
        }
    };
    // While the collections are made again after a write that kept the shapes, the data
    // version as it is.
    let rewarming = match (version, made_for) {
        (None, Some(made_for)) => data_version(state, entry).filter(|now| now.1 == made_for.1),
        _ => None,
    };
    // The facet index each collection's tile is drawn from (#870), and the data version its
    // tile is kept for. The index of the data as it is, kept for it; while the collections
    // are made again after a write, that is the index the warm-up brought up to date from the
    // one before (#508), with these collections, and its tiles are kept for the data as it is
    // too, where they were thrown away. Until it is, the last index before the write, when it
    // was made from a collection that reads the same, for the default view: its tiles show
    // the data before the write, until the warm-up brings the index up to date (a few seconds
    // after a small write), rather than each layer taking a query, and are kept for no version
    // (nor tagged with one); that warm-up is started.
    let mut indexes: HashMap<
        &str,
        (
            Arc<crate::facet_index::Index>,
            Option<crate::ogc::DataVersion>,
        ),
    > = HashMap::new();
    let mut last_used = false;
    for c in &shown {
        let Some(now) = version.or(rewarming.filter(|_| previewed.is_none())) else {
            continue;
        };
        let drawn_from = crate::facet_index::of(entry, view, now, &c.id)
            .map(|i| (i, Some(now)))
            .or_else(|| {
                // The default view's alone: the warm-up brings no limited view's index up to
                // date, so a limited reader's last one would answer until it ends, also with
                // features a write took out of its view.
                if view.fingerprint().is_some() {
                    return None;
                }
                let (_, last) = crate::facet_index::before(entry, view, now, &c.id)?;
                last.made_from(c).then_some((last, None))
            });
        if let Some(drawn_from) = drawn_from {
            last_used |= drawn_from.1.is_none();
            indexes.insert(&c.id, drawn_from);
        }
    }
    if last_used {
        warm_in_background(state, entry);
        // Nor is the answer tagged or kept as that of the data as it is.
        headers.retain(|(name, _)| *name != "ETag" && *name != "Cache-Control");
        headers.push(("Cache-Control", cache_control(false)));
    }
    // The data version a collection's tile is kept for: see `indexes`; that of the request's
    // collections when it is read with its query.
    let kept_for = |c: &Collection| match indexes.get(c.id.as_str()) {
        Some((_, v)) => *v,
        None => version,
    };
    let key = |c: &Collection| {
        let name = match filters.get(c.id.as_str()) {
            Some(f) => format!("{}?{}", c.id, f.signature),
            None => c.id.clone(),
        };
        kept_for(c).map(|v| (entry.id, grants, v, name, z, x, y))
    };
    // While the collections are made again after a write, the unfiltered tiles that the write
    // left as they were, carried over to the data as it is once the facet index was brought up
    // to date (#596), answer too: they were drawn from the same features.
    let carried = rewarming.filter(|_| grants.is_none());
    let mut tiles: HashMap<&str, Arc<Vec<u8>>> = HashMap::new();
    {
        let mut cache = entry
            .map
            .tiles
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for c in &shown {
            let kept = key(c).or_else(|| {
                let now = carried.filter(|_| !filters.contains_key(c.id.as_str()))?;
                Some((entry.id, None, now, c.id.clone(), z, x, y))
            });
            if let Some(tile) = kept.and_then(|k| cache.get(&k)) {
                tiles.insert(&c.id, tile);
            }
        }
    }
    let missing: Vec<&Collection> = shown
        .iter()
        .copied()
        .filter(|c| !tiles.contains_key(c.id.as_str()))
        .collect();
    // The features whose boxes, in the collection's facet index for the data as it is,
    // meet the tile's window (#557): a layer with none is empty, and one with a few is read
    // for those alone, where the window's query found every feature of the store's spatial
    // index whose ways lead to one of the class (most z15 tiles of RINF: 2 to 6 of 31 layers
    // hold a feature).
    let near = tile_rect(z, x, y);
    let mut found: HashMap<&str, (Arc<crate::facet_index::Index>, Vec<u32>)> = HashMap::new();
    let (empty, missing): (Vec<&Collection>, Vec<&Collection>) =
        missing.into_iter().partition(|c| {
            let Some((index, positions)) = indexes.get(c.id.as_str()).and_then(|(index, _)| {
                let positions = index.near(&near, THIN_FROM)?;
                Some((Arc::clone(index), positions))
            }) else {
                return false;
            };
            let none = positions.is_empty();
            found.insert(&c.id, (index, positions));
            none
        });
    // An unfiltered layer is drawn from the geometries its facet index holds (#599), with
    // no query; a filtered or coloured one, or one whose index holds no geometries (one
    // outside CRS84), is read with its query, for the features near the tile.
    let (from_index, missing): (Vec<&Collection>, Vec<&Collection>) =
        missing.into_iter().partition(|c| {
            found.get(c.id.as_str()).is_some_and(|(i, _)| {
                i.draws() && filters.get(c.id.as_str()).is_none_or(|f| f.answered_by(i))
            })
        });
    // A collection read with a query for want of its index, or of the boxes in it, which the
    // warm-up's time ran out before: made in the background, for the next tiles (#643).
    if let Some(v) = version
        && previewed.is_none()
        && view.fingerprint().is_none()
    {
        for c in &missing {
            if crate::facet_index::of(entry, view, v, &c.id).is_none_or(|i| i.boxes_cut())
                && !crate::facet_index::too_large_for(entry, view, &c.id)
            {
                index_later(state, entry, c, v);
            }
        }
    }
    // A query names the features near the tile only when it may draw them all: more are
    // read from the window, as an index that found too many did before (#597).
    // A query names them only from the index of the data as it is: the last one before a
    // write misses what the write added.
    let current = |id: &str| indexes.get(id).is_some_and(|(_, v)| v.is_some());
    let candidates: HashMap<&str, Vec<String>> = found
        .iter()
        .filter(|(id, (_, positions))| {
            current(id) && positions.len() <= MAX_FEATURES && missing.iter().any(|c| c.id == **id)
        })
        .map(|(id, (index, positions))| (*id, positions.iter().map(|i| index.name(*i)).collect()))
        .collect();
    let mut made: Layers = empty
        .iter()
        .map(|c| (c.id.clone(), encode_tile(&c.id, EXTENT, &[])))
        .collect();
    // What the builds of this tile may hold (#633).
    let budget = Budget::of(state, entry);
    // The features of a text filter, found once for the layers it filters (#771): it finds
    // those the text index matches, which a layer's facet index then tests as its facets.
    // Found once for the data as it is, for every tile, feature list and facet count that
    // asks (#935); a tile finds its own when they are more than may be kept, or the data has
    // no version.
    let searched_in = version.or(rewarming);
    let mut searched: HashMap<&str, (Arc<matches::Matches>, Option<Taken>)> = HashMap::new();
    for c in &from_index {
        if let Some(search) = filters.get(c.id.as_str()).and_then(|f| f.search.as_ref())
            && !searched.contains_key(search.pattern.as_str())
        {
            let shared = match searched_in {
                Some(v) => matches::shared(entry, view, v, search, timeout)?,
                None => None,
            };
            let found = match shared {
                Some(found) => (found, None),
                None => {
                    let (found, taken) =
                        text_matches(entry, search, timeout, view, &budget, &c.id, (z, x, y))?;
                    (Arc::new(found), Some(taken))
                }
            };
            searched.insert(search.pattern.as_str(), found);
        }
    }
    let draw = |c: &Collection| {
        let (index, positions) = &found[c.id.as_str()];
        let filter = filters.get(c.id.as_str());
        let among = filter
            .and_then(|f| f.search.as_ref())
            .and_then(|s| searched.get(s.pattern.as_str()))
            .map(|(m, _)| m.as_ref());
        // Drawn and encoded from the index, a step of the request (#885); layers drawn at
        // once each add their own time to it.
        view.step("draw from index", || {
            index_tile(c, index, positions, filter, among, z, x, y, &budget)
        })
    };
    let near = |c: &&Collection| found[c.id.as_str()].1.len();
    let drawn = drawn_in_parallel(&from_index, near, |c| draw(c));
    for (c, tile) in from_index.iter().zip(drawn) {
        if let Some(tile) = tile? {
            made.push((c.id.clone(), tile));
        }
    }
    drop(searched);
    // A layer whose window test could not be made is read with its query.
    let (from_index, read): (Vec<&Collection>, Vec<&Collection>) = from_index
        .into_iter()
        .partition(|c| made.iter().any(|(id, _)| *id == c.id));
    let candidates: HashMap<&str, Vec<String>> = candidates
        .into_iter()
        .chain(read.iter().filter_map(|c| {
            let (index, positions) = &found[c.id.as_str()];
            (current(&c.id) && positions.len() <= MAX_FEATURES).then(|| {
                (
                    c.id.as_str(),
                    positions.iter().map(|i| index.name(*i)).collect(),
                )
            })
        }))
        .collect();
    let missing: Vec<&Collection> = missing.into_iter().chain(read).collect();
    let made = made.into_iter().chain(make_tiles(
        entry,
        &missing,
        &filters,
        &candidates,
        z,
        x,
        y,
        timeout,
        view,
        &budget,
    )?);
    let missing: Vec<&Collection> = empty.into_iter().chain(from_index).chain(missing).collect();
    for (id, tile) in made {
        let tile = Arc::new(tile);
        if let Some(collection) = missing.iter().find(|c| c.id == id)
            && let Some(key) = key(collection)
        {
            entry
                .map
                .tiles
                .cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, Arc::clone(&tile));
        }
        if let Some(collection) = missing.iter().find(|c| c.id == id) {
            tiles.insert(&collection.id, tile);
        }
    }
    let mut body = Vec::new();
    for c in &shown {
        if let Some(tile) = tiles.get(c.id.as_str()) {
            body.extend_from_slice(tile);
        }
    }
    if grants.is_some() && version.is_some() && !last_used {
        let tag = content_tag(&body);
        headers.push(("ETag", tag.clone()));
        if matched(&tag) {
            return Ok(not_modified(headers));
        }
        // The same key holds the same bytes: their gzipped copy may be kept already.
        if gzip
            && let Some(zipped) = answer_key.as_ref().and_then(|k| {
                entry
                    .map
                    .tiles
                    .cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(k)
            })
        {
            return Ok(reply_gzipped(zipped, headers));
        }
    }
    if gzip && let Some(zipped) = crate::gzip(&body) {
        let zipped = Arc::new(zipped);
        if let Some(key) = answer_key.filter(|_| !last_used) {
            entry
                .map
                .tiles
                .cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, Arc::clone(&zipped));
        }
        return Ok(reply_gzipped(zipped, headers));
    }
    let mut reply = Reply::bytes(200, MEDIA_TYPE, body);
    reply.headers = headers;
    Ok(reply)
}

/// The query parameters, sorted, as one string: the same for the same answer however the
/// client orders them.
fn canonical(params: &Params) -> String {
    let mut pairs: Vec<&(String, String)> = params.0.iter().collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", crate::json_string(k), crate::json_string(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The tile version of `entry` (#869, DR 0014): 16 hex digits naming the data its tiles show,
/// for their URLs (`?v=`). It changes with the data version, the server's version, the
/// dataset's attach (a restart can give an old generation to other data) and every load of
/// the access configuration (a reload may limit what anonymous callers read). None when the
/// store keeps no data version.
pub(crate) fn tile_version(state: &State, entry: &Entry) -> Option<String> {
    Some(tile_version_of(state, entry, data_version(state, entry)?))
}

/// The [tile version](tile_version) of `entry` at data version `version`.
fn tile_version_of(state: &State, entry: &Entry, version: crate::ogc::DataVersion) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut hasher);
    entry.attached.hash(&mut hasher);
    entry.id.hash(&mut hasher);
    version.hash(&mut hasher);
    state
        .auth
        .as_ref()
        .map(crate::auth::Auth::loads)
        .hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// The `Cache-Control` of a tile answer (#869, DR 0014). One that may be kept for
/// `--tile-max-age` without asking again (`immutable`) has the data version's tag (`tagged`:
/// a caller who reads everything, of the data as it is, not drawn from the index before a
/// write, no preview) and was asked with the tile version of that data (`current`): `public`
/// for an anonymous caller, `private` for a signed-in one, whose tile a shared cache must not
/// hand to others. Any other answer is asked again each time: `private` for a caller limited
/// to some graphs or rows.
fn tile_cache_control(
    max_age: u64,
    tagged: bool,
    current: bool,
    anonymous: bool,
    limited: bool,
) -> String {
    match (max_age, tagged && current, anonymous, limited) {
        (_, _, _, true) => "private, no-cache".to_owned(),
        (1.., true, true, false) => format!("public, max-age={max_age}, immutable"),
        (1.., true, false, false) => format!("private, max-age={max_age}, immutable"),
        _ => "no-cache".to_owned(),
    }
}

/// The data version as `style.json` shows it, for citing (#37): the store's write generation,
/// and `-` and the version of the dataset's own shapes when it has some.
fn shown_data_version(state: &State, entry: &Entry) -> Option<String> {
    data_version(state, entry).map(|(generation, shapes)| match shapes {
        Some(shapes) => format!("{generation}-{shapes}"),
        None => generation.to_string(),
    })
}

/// The response header that carries the [tile version](tile_version) on the map's other
/// answers, for a page to move its tiles to a new one on the way (#869).
pub(crate) const TILE_VERSION_HEADER: &str = "TripleTrail-Tile-Version";

/// The query parameter of a tile URL that names its [tile version](tile_version): no filter,
/// nor a facet's bare key.
const TILE_VERSION_KEY: &str = "v";

/// `reply` with the [`TILE_VERSION_HEADER`] of `entry`, when it has a version.
fn with_tile_version(reply: &mut Reply, state: &State, entry: &Entry) {
    if let Some(token) = tile_version(state, entry) {
        reply.headers.push((TILE_VERSION_HEADER, token));
    }
}

/// `GET /{ds}/tiles/version` (#869): the [tile version](tile_version) and the data version,
/// never kept, with the token as its tag; it reads the data version only, never the
/// collections, so it stays quick while they are made again after a write. `tilesBehind` says
/// that tiles may still be drawn from the data before the last write (#2184), and the warm-up
/// that ends it is started: a page that shows them asks again until it is false. A limited
/// view's tiles never are.
fn version_reply(
    state: &Arc<State>,
    entry: &Arc<Entry>,
    request: &tiny_http::Request,
    view: &View,
) -> Reply {
    let token = tile_version(state, entry);
    let behind = view.fingerprint().is_none()
        && data_version(state, entry).is_some_and(|now| crate::facet_index::behind(entry, now));
    if behind {
        warm_in_background(state, entry);
    }
    let shown = shown_data_version(state, entry);
    let mut headers = vec![("Cache-Control", "no-cache".to_owned())];
    if let Some(token) = &token {
        let tag = format!("\"{token}{}\"", if behind { "-behind" } else { "" });
        headers.push((TILE_VERSION_HEADER, token.clone()));
        headers.push(("ETag", tag.clone()));
        if crate::request_header(request, "If-None-Match").is_some_and(|v| matches_tag(v, &tag)) {
            let mut reply = Reply::empty(304);
            reply.headers = headers;
            return reply;
        }
    }
    let body =
        serde_json::json!({ "tileVersion": token, "dataVersion": shown, "tilesBehind": behind });
    let mut reply = Reply::bytes(200, "application/json", body.to_string().into_bytes());
    reply.headers = headers;
    reply
}

/// A tile answer's `ETag` (weak: the gzipped and plain bytes share it). It holds when the
/// dataset was attached, so a restart (whose store generations may start again) or a dataset
/// attached again gives new tags, and the server's version, whose tiles may differ.
#[allow(clippy::too_many_arguments)]
fn answer_tag(
    entry: &Entry,
    grants: Option<u64>,
    version: crate::ogc::DataVersion,
    answer: &str,
    z: u32,
    x: u32,
    y: u32,
) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut hasher);
    entry.attached.hash(&mut hasher);
    entry.id.hash(&mut hasher);
    grants.hash(&mut hasher);
    version.hash(&mut hasher);
    answer.hash(&mut hasher);
    (z, x, y).hash(&mut hasher);
    format!("W/\"{:016x}\"", hasher.finish())
}

/// The tag of a tile answer by its bytes, for a caller who reads only some graphs or rows.
fn content_tag(body: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut hasher);
    body.hash(&mut hasher);
    format!("W/\"{:016x}\"", hasher.finish())
}

/// Whether an `If-None-Match` value names `tag` (or is `*`), compared weakly.
fn matches_tag(header: &str, tag: &str) -> bool {
    let opaque = |t: &str| t.trim().trim_start_matches("W/").to_owned();
    let tag = opaque(tag);
    header
        .split(',')
        .any(|t| t.trim() == "*" || opaque(t) == tag)
}

/// Tile answers being made, by tag: whether each is done, and a signal when it is.
type Builds = HashMap<String, Arc<(Mutex<bool>, std::sync::Condvar)>>;
static BUILDS: LazyLock<Mutex<Builds>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The making of one tile answer, by the request that makes it (#595): dropped when that is
/// done, however it ends, which wakes the requests waiting for it.
struct Building(String, Arc<(Mutex<bool>, std::sync::Condvar)>);

/// How long a request waits for another to make the same answer, at most.
const BUILD_WAIT: Duration = Duration::from_secs(120);

impl Building {
    /// Makes the answer of `tag` this request's to build, or, when another request builds it,
    /// waits until that one is done (or `timeout` passes) and gives `None`: its tiles are then
    /// in the cache.
    fn start(tag: &str, timeout: Option<Duration>) -> Option<Self> {
        let other = {
            let mut builds = BUILDS.lock().unwrap_or_else(|e| e.into_inner());
            match builds.get(tag) {
                Some(other) => Arc::clone(other),
                None => {
                    let mine = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
                    builds.insert(tag.to_owned(), Arc::clone(&mine));
                    return Some(Self(tag.to_owned(), mine));
                }
            }
        };
        let (done, signal) = &*other;
        let wait = timeout.map_or(BUILD_WAIT, |t| t.min(BUILD_WAIT));
        let guard = done.lock().unwrap_or_else(|e| e.into_inner());
        drop(
            signal
                .wait_timeout_while(guard, wait, |done| !*done)
                .unwrap_or_else(|e| e.into_inner()),
        );
        None
    }
}

impl Drop for Building {
    fn drop(&mut self) {
        BUILDS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
        let (done, signal) = &*self.1;
        *done.lock().unwrap_or_else(|e| e.into_inner()) = true;
        signal.notify_all();
    }
}

/// The collections an `all` tile draws (#444), in the map's order: those `collection=ID` names
/// (repeated), or every one when it names none. And those `allZoom=ID` names, drawn below their
/// `tts:minZoom` too: each one of the collections named, or any one when none are. A name that
/// is no collection is a 400 that says which.
///
/// Tiles are kept per layer, and a layer's tile is the same whichever collections are asked
/// for and whatever zoom they are drawn from: the two only choose the layers of the answer,
/// which is put together for each request and never kept as a whole.
fn all_selection<'a>(
    collections: &'a [Collection],
    params: &'a Params,
) -> Result<(Vec<&'a Collection>, Vec<&'a str>), HttpError> {
    let named = |key: &str| -> Result<Vec<&'a str>, HttpError> {
        let mut ids = Vec::new();
        for (k, id) in &params.0 {
            if k != key {
                continue;
            }
            if !collections.iter().any(|c| c.id == *id) {
                return Err(HttpError::bad_request(format!(
                    "{key}={id}: no collection {id}"
                )));
            }
            ids.push(id.as_str());
        }
        Ok(ids)
    };
    let asked = named("collection")?;
    let every_zoom = named("allZoom")?;
    if !asked.is_empty()
        && let Some(id) = every_zoom.iter().find(|id| !asked.contains(id))
    {
        return Err(HttpError::bad_request(format!(
            "allZoom={id}: {id} is not one of the collections asked for"
        )));
    }
    let chosen = collections
        .iter()
        .filter(|c| asked.is_empty() || asked.contains(&c.id.as_str()))
        .collect();
    Ok((chosen, every_zoom))
}

/// Values of one facet a filter takes at most.
const MAX_FILTER_VALUES: usize = 1_000;
/// Values of one facet counted at most (the most frequent).
const FACET_VALUES: usize = 50;
/// The most classes a map coloured by a range draws: the web UI's colours for them.
const RANGE_CLASSES: usize = 8;

/// IRIs one query for facet values' labels names at most.
const LABEL_BATCH: usize = 500;
/// Data versions, callers and languages whose facet value labels are kept, at most.
const LABELLED_KEPT: usize = 256;
/// Facet values whose labels are kept for one of them, at most.
const LABELLED_IRIS: usize = 100_000;
/// Dataset, grants' fingerprint, data version and language.
type LabelledKey = (u64, Option<u64>, crate::ogc::DataVersion, String);
/// The labels of facet values found for a data version and language (#260): `None` for a
/// value without one.
type Labelled = HashMap<LabelledKey, HashMap<String, Option<String>>>;

/// How well a label in `lang` suits a reader of `wanted` (lower is better, #260): the
/// reader's language, then its primary language (`en` for `en-GB`, either way round), then
/// English, then no language, then any other.
pub(crate) fn label_rank(lang: Option<&str>, wanted: &str) -> u8 {
    match lang.map(|l| wanted_rank(l, wanted)) {
        Some(Ok(rank)) => rank,
        Some(Err(after)) if primary(lang.unwrap_or_default()).eq_ignore_ascii_case("en") => after,
        None => (wanted.split(',').count() * 2).min(usize::from(u8::MAX - 3)) as u8 + 1,
        Some(Err(after)) => after + 2,
    }
}

/// How well a label in `lang` suits a reader of `wanted`, languages separated by commas with the
/// most wanted first: 0 for the first of them, 1 for another variety of it (`en-GB` and `en`,
/// either way round), 2 and 3 for the second, and so on. `Err` when it is none of them, with
/// the rank after them all.
pub(crate) fn wanted_rank(lang: &str, wanted: &str) -> Result<u8, u8> {
    let mut rank = 0u8;
    for w in wanted.split(',').map(str::trim) {
        if lang.eq_ignore_ascii_case(w) {
            return Ok(rank);
        }
        if primary(lang).eq_ignore_ascii_case(primary(w)) {
            return Ok(rank.saturating_add(1));
        }
        // As far as a rank goes, with room for the three after it.
        rank = rank.saturating_add(2).min(u8::MAX - 3);
    }
    Err(rank)
}

fn primary(tag: &str) -> &str {
    tag.split('-').next().unwrap_or(tag)
}

/// Whether `tag` can be a language tag: letters, digits and hyphens only.
pub(crate) fn is_language_tag(tag: &str) -> bool {
    !tag.is_empty() && tag.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

/// Names the facets of `answers` (each one collection's [`facet_counts`]) in `lang`, where
/// their shapes have names in several languages (#1736). The counts are kept with the name for
/// any reader.
fn name_facets(answers: &mut [serde_json::Value], collections: &[Collection], lang: &str) {
    for answer in answers {
        let Some(c) = collections
            .iter()
            .find(|c| answer["collection"].as_str() == Some(c.id.as_str()))
        else {
            continue;
        };
        for facet in answer["facets"].as_array_mut().into_iter().flatten() {
            let known = c
                .facets
                .iter()
                .find(|f| facet["key"].as_str() == Some(f.key.as_str()));
            if let Some(name) = known.and_then(|f| crate::ogc::name_for(&f.names, lang)) {
                facet["title"] = name.into();
            }
        }
    }
}

/// Labels the IRI values of the facets of `answers` (each one collection's
/// [`facet_counts`]): the `rdfs:label` or `skos:prefLabel` that suits a reader of `lang`
/// best ([`label_rank`]), without what `strip` matches (#260). The counts are kept for the
/// data version whatever the language; the labels are looked up for each request.
fn label_values(
    entry: &Entry,
    answers: &mut [serde_json::Value],
    lang: &str,
    strip: Option<&regex::Regex>,
    timeout: Option<Duration>,
    view: &View,
    version: Option<crate::ogc::DataVersion>,
) -> Result<(), HttpError> {
    let iris: Vec<String> = answers
        .iter()
        .filter_map(|a| a["facets"].as_array())
        .flatten()
        .flat_map(|f| {
            let combined = f["combinations"].as_array().into_iter().flatten();
            std::iter::once(f).chain(combined)
        })
        .filter_map(|f| f["values"].as_array())
        .flatten()
        .filter_map(|v| v["value"].as_str())
        .map(str::to_owned)
        .collect();
    let labels = labels_of(entry, iris, lang, strip, timeout, view, version)?;
    for answer in answers {
        // `get_mut`, not indexing, which would add the keys an answer has not.
        let Some(facets) = answer.get_mut("facets").and_then(|f| f.as_array_mut()) else {
            continue;
        };
        let label = |of: &mut serde_json::Value| {
            let values = of.get_mut("values").and_then(|v| v.as_array_mut());
            for value in values.into_iter().flatten() {
                if let Some(label) = value["value"].as_str().and_then(|v| labels.get(v)) {
                    value["label"] = label.clone().into();
                }
            }
        };
        for facet in facets {
            label(facet);
            let combined = facet.get_mut("combinations").and_then(|c| c.as_array_mut());
            combined.into_iter().flatten().for_each(label);
        }
    }
    Ok(())
}

/// The query for the labels `?l` of the IRIs `values`, as `?v`, for [`labels_of`].
///
/// The label properties as `VALUES`, not a path: the path `a|b` reads every label of the store
/// before the values join it (on 300,000 labels, 35 ms against 3 ms; seconds on RINF).
fn labels_query(values: &str) -> String {
    format!(
        "SELECT ?v ?l WHERE {{ VALUES ?v {{ {values} }} \
           VALUES ?p {{ <http://www.w3.org/2000/01/rdf-schema#label> \
           <http://www.w3.org/2004/02/skos/core#prefLabel> }} \
           ?v ?p ?l FILTER(isLiteral(?l)) }}"
    )
}

/// The labels of those of `iris` that are IRIs and have one: the `rdfs:label` or
/// `skos:prefLabel` that suits a reader of `lang` best ([`label_rank`]), without what `strip`
/// matches (#260). Kept for the data version and language, those without a label too, so
/// that the map's facets and the OGC items' properties (#356) look each one up once.
pub(crate) fn labels_of(
    entry: &Entry,
    mut iris: Vec<String>,
    lang: &str,
    strip: Option<&regex::Regex>,
    timeout: Option<Duration>,
    view: &View,
    version: Option<crate::ogc::DataVersion>,
) -> Result<HashMap<String, String>, HttpError> {
    iris.retain(|v| NamedNode::new(v.as_str()).is_ok());
    iris.sort_unstable();
    iris.dedup();
    // The labels found before for this data version (whose shapes give `strip`) and
    // language: looking them up again took longer than the counts kept for it.
    let key = version.map(|v| (entry.id, view.fingerprint(), v, lang.to_owned()));
    let mut labels: HashMap<String, String> = HashMap::new();
    if let Some(key) = &key {
        let kept = entry
            .map
            .tiles
            .labelled
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(known) = kept.get(key) {
            iris.retain(|i| match known.get(i) {
                Some(label) => {
                    if let Some(label) = label {
                        labels.insert(i.clone(), label.clone());
                    }
                    false
                }
                None => true,
            });
        }
    }
    let mut best: HashMap<String, (u8, String)> = HashMap::new();
    for batch in iris.chunks(LABEL_BATCH) {
        let values: Vec<String> = batch.iter().map(|i| format!("<{i}>")).collect();
        let rows = run(entry, &labels_query(&values.join(" ")), timeout, view)?;
        for row in rows {
            let (Some(Term::NamedNode(v)), Some(Term::Literal(l))) = (&row[0], &row[1]) else {
                continue;
            };
            let rank = label_rank(l.language(), lang);
            let label = l.value();
            match best.get(v.as_str()) {
                // Of two labels as good, the least, so that every answer is the same.
                Some((r, known)) if (*r, known.as_str()) <= (rank, label) => {}
                _ => {
                    best.insert(v.as_str().to_owned(), (rank, label.to_owned()));
                }
            }
        }
    }
    for (iri, (_, label)) in best {
        labels.insert(iri, crate::ogc::stripped(&label, strip));
    }
    if let Some(key) = key
        && !iris.is_empty()
    {
        let mut kept = entry
            .map
            .tiles
            .labelled
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Of the dataset's other data versions only the newest stays: after a write the
        // facets are answered stale, with the counts and labels of the version before, until
        // the warm-up has made them again for the new one (#540).
        let other = kept
            .keys()
            .filter(|k| k.0 == key.0 && k.2 != key.2)
            .map(|k| k.2)
            .max();
        kept.retain(|k, _| k.0 != key.0 || k.2 == key.2 || Some(k.2) == other);
        if kept.len() >= LABELLED_KEPT {
            kept.clear();
        }
        let known = kept.entry(key).or_default();
        if known.len() + iris.len() > LABELLED_IRIS {
            known.clear();
        }
        // Those without a label too, so that they are not looked up again.
        for iri in iris {
            let label = labels.get(&iri).cloned();
            known.insert(iri, label);
        }
    }
    Ok(labels)
}

/// What a tile carries of a feature's values of a facet.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Carries {
    /// A range facet: the highest number, which the map puts in a class.
    Highest,
    /// A values facet: the one value as text, or [`MIXED`] when the feature has several.
    One,
    /// A values facet with `combinations=true` (#2369): all of them, as [`combination`] writes
    /// them.
    Combination,
}

impl Carries {
    fn of(facet: &Facet, combinations: bool) -> Self {
        match (facet.range, combinations) {
            (true, _) => Self::Highest,
            (false, true) => Self::Combination,
            (false, false) => Self::One,
        }
    }
}

/// Before, between and after the values of a [`combination`]: U+001F, the unit separator. An IRI
/// cannot hold it.
const BETWEEN: char = '\u{1f}';
/// The bytes a [`combination`] takes at most.
const MAX_COMBINATION: usize = 2048;

/// The distinct values of a feature as one text (#2369): sorted, with [`BETWEEN`] before the first,
/// between two and after the last, so that a client finds one value with a substring test.
/// [`MIXED`] when that is over [`MAX_COMBINATION`] or a value holds the separator itself; None
/// without a value.
fn combination<'a>(values: impl IntoIterator<Item = &'a Term>) -> Option<String> {
    let mut texts: Vec<_> = values
        .into_iter()
        .filter_map(crate::numbers::value_text)
        .collect();
    texts.sort_unstable();
    texts.dedup();
    together(&texts)
}

/// The [`combination`] of `texts`, sorted and each once.
fn together(texts: &[std::borrow::Cow<'_, str>]) -> Option<String> {
    if texts.is_empty() {
        return None;
    }
    let mut out = String::from(BETWEEN);
    for text in texts {
        if text.contains(BETWEEN) || out.len() + text.len() + 1 > MAX_COMBINATION {
            return Some(MIXED.to_owned());
        }
        out.push_str(text);
        out.push(BETWEEN);
    }
    Some(out)
}

/// Whether `combinations=true` asks for the combinations of values (#2369).
fn combinations_of(params: &Params) -> Result<bool, HttpError> {
    match params.get("combinations") {
        None => Ok(false),
        Some("true") => Ok(true),
        Some(other) => Err(HttpError::bad_request(format!(
            "combinations: {other} is not true"
        ))),
    }
}

/// A collection's facet filters, as SPARQL over `?f`, and a signature of them for the cache.
#[derive(Default)]
struct Filter {
    sparql: String,
    signature: String,
    /// The pattern that binds `?v` to the values of `?f` of the facet whose value each
    /// feature carries as `value` (`color.{id}={key}`, or `color={key}` when bare), for a map
    /// coloured by it, and what a feature carries of them.
    color: Option<(String, Carries)>,
    /// The key of the facet the map is coloured by, when it is one.
    color_key: Option<String>,
    /// The facets whose value each feature also carries as a property named after the facet's
    /// key (`prop.{id}={key}`, repeatable, or `prop={key}` when bare, #589): the key, the
    /// pattern that binds `?v`, and what a feature carries. In key order, each once.
    props: Vec<(String, String, Carries)>,
    /// Whether a computed facet (`tts:select`) is among the filters or is the colour: queries
    /// that read it get at most [`COMPUTED_TIMEOUT`], as the facet's own counts do.
    computed: bool,
    /// The facet filters as tests on a feature's values in the facet index (#600), which a
    /// tile then tests without a query, with those of the scope's graphs (#868): None when
    /// one cannot be (a text facet, a range of dates, a filter of the scope other than
    /// `bbox`, `graph` and `q`: area, other layers, datetime).
    tests: Option<Vec<Test>>,
    /// With `tests`, the pattern over `?f` of a text filter (`q`), whose features a tile
    /// finds once and tests in the facet index too (#771).
    search: Option<matches::Search>,
    /// With `tests`, the window of a `bbox` (CRS84 WKT), which a tile tests on the features'
    /// boxes and geometries in the facet index (#868).
    window: Option<String>,
}

impl Filter {
    /// Whether a tile can test it and read its colour and `prop.` values in `index` (#600):
    /// each facet it tests or carries was read there.
    fn answered_by(&self, index: &crate::facet_index::Index) -> bool {
        self.tests
            .as_ref()
            .is_some_and(|t| t.iter().all(|t| index.has_column(t.key())))
            && self.color_key.as_ref().is_none_or(|k| index.has_column(k))
            && self.props.iter().all(|(k, _, _)| index.has_column(k))
    }
}

/// One facet filter of a [`Filter`], on the values of the facet `key` (#600).
enum Test {
    /// A value whose text is one of these or that is one of these numbers (as
    /// [`crate::numbers::plain`] writes them), or (`missing`) no value at all.
    Values {
        key: String,
        texts: HashSet<String>,
        numbers: HashSet<String>,
        missing: bool,
    },
    /// A number from `min` to `max`, or (`missing`) no value at all.
    Range {
        key: String,
        min: Option<f64>,
        max: Option<f64>,
        missing: bool,
    },
    /// No value at all.
    Missing { key: String },
}

impl Test {
    fn key(&self) -> &str {
        match self {
            Test::Values { key, .. } | Test::Range { key, .. } | Test::Missing { key } => key,
        }
    }

    /// Whether a feature with `values` (its bound values of the facet) passes, as the SPARQL
    /// of [`facet_filter`] tests it.
    fn passes(&self, values: &[&Term]) -> bool {
        let text = |t: &Term| match t {
            Term::NamedNode(n) => Some(n.as_str().to_owned()),
            Term::Literal(l) => Some(l.value().to_owned()),
            _ => None,
        };
        match self {
            Test::Missing { .. } => values.is_empty(),
            Test::Values {
                texts,
                numbers,
                missing,
                ..
            } => {
                (*missing && values.is_empty())
                    || values.iter().any(|v| {
                        text(v).is_some_and(|t| texts.contains(&t))
                            || (!numbers.is_empty()
                                && crate::numbers::plain_term(v)
                                    .is_some_and(|n| numbers.contains(&n)))
                    })
            }
            Test::Range {
                min, max, missing, ..
            } => {
                (*missing && values.is_empty())
                    || values.iter().any(|v| {
                        number(v).is_some_and(|n| {
                            min.is_none_or(|m| n >= m) && max.is_none_or(|m| n <= m)
                        })
                    })
            }
        }
    }
}

/// What makes `?v` a value of a range facet of numbers, as [`number`] reads it: no text, no
/// literal that its datatype does not allow, and not NaN, which is not even equal to itself
/// (#2582).
const IS_NUMBER: &str = "isNumeric(?v) && ?v <= ?v";

/// What makes `?v` a value of a range facet without numbers: a date or time that its datatype
/// allows, for only those can be compared with another (#2582). The year 1 is far enough from any
/// date for the comparison not to hang on a time zone.
const IS_DATE: &str = "!isNumeric(?v) && COALESCE(\
    ?v < \"0001-01-01\"^^<http://www.w3.org/2001/XMLSchema#date>, \
    ?v < \"0001-01-01T00:00:00\"^^<http://www.w3.org/2001/XMLSchema#dateTime>, \
    ?v < \"0001\"^^<http://www.w3.org/2001/XMLSchema#gYear>, \
    ?v < \"0001-01\"^^<http://www.w3.org/2001/XMLSchema#gYearMonth>, \
    ?v < \"00:00:00\"^^<http://www.w3.org/2001/XMLSchema#time>, \
    ?v < \"00:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#time>) IN (true, false)";

/// A bound of a range facet as an answer gives it: a number, or `INF` and `-INF`, which JSON
/// has no number for.
fn bound_json(n: f64) -> serde_json::Value {
    if n.is_finite() {
        n.into()
    } else if n > 0.0 {
        "INF".into()
    } else {
        "-INF".into()
    }
}

/// The number that [`bound_json`] wrote; None for a date or time.
fn bound_number(bound: &serde_json::Value) -> Option<f64> {
    match bound.as_str() {
        Some("INF") => Some(f64::INFINITY),
        Some("-INF") => Some(f64::NEG_INFINITY),
        _ => bound.as_f64(),
    }
}

/// The number a literal of an XSD numeric datatype holds, as [`IS_NUMBER`] takes it.
pub(crate) fn number(t: &Term) -> Option<f64> {
    literal_number(t).filter(|n| !n.is_nan())
}

/// Whether `t` is a date or time that its datatype allows, as [`IS_DATE`] takes it.
fn is_date(t: &Term) -> bool {
    use oxsdatatypes::{Date, DateTime, GYear, GYearMonth, Time};
    let Term::Literal(l) = t else {
        return false;
    };
    let text = l.value();
    let datatype = l.datatype().as_str();
    match datatype.strip_prefix("http://www.w3.org/2001/XMLSchema#") {
        Some("date") => text.parse::<Date>().is_ok(),
        Some("dateTime" | "dateTimeStamp") => text.parse::<DateTime>().is_ok(),
        Some("gYear") => text.parse::<GYear>().is_ok(),
        Some("gYearMonth") => text.parse::<GYearMonth>().is_ok(),
        Some("time") => text.parse::<Time>().is_ok(),
        _ => false,
    }
}

fn literal_number(t: &Term) -> Option<f64> {
    use oxsdatatypes::{Decimal, Double, Float, Integer};
    const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
    let Term::Literal(l) = t else {
        return None;
    };
    let text = l.value();
    // As the evaluator reads a literal (`isNumeric`): a lexical form its datatype does not
    // parse is no number.
    match l.datatype().as_str().strip_prefix(XSD)? {
        "float" => Some(f64::from(Double::from(text.parse::<Float>().ok()?))),
        "double" => Some(f64::from(text.parse::<Double>().ok()?)),
        "decimal" => {
            // Decimals of more than 18 fraction digits are rounded, not refused.
            let valid = text.parse::<Decimal>().is_ok()
                || text.split_once('.').is_some_and(|(head, fraction)| {
                    fraction
                        .split_at_checked(18)
                        .is_some_and(|(kept, dropped)| {
                            dropped.bytes().all(|c| c.is_ascii_digit())
                                && format!("{head}.{kept}").parse::<Decimal>().is_ok()
                        })
                });
            valid.then(|| text.parse().ok()).flatten()
        }
        "integer" | "nonPositiveInteger" | "negativeInteger" | "long" | "int" | "short"
        | "byte" | "nonNegativeInteger" | "unsignedLong" | "unsignedInt" | "unsignedShort"
        | "unsignedByte" | "positiveInteger" => {
            Some(f64::from(Double::from(text.parse::<Integer>().ok()?)))
        }
        _ => None,
    }
}

/// The facet filters of `collection` in `params`: `{id}.{key}=value`, and `{key}=value` too
/// when `bare` (its tiles, facets and features; not an `area=layer:{id}`). Several values of
/// one key are alternatives; keys must all hold. Values are compared with the property's values as text,
/// as the OGC API's property filters. `tts:Facet-Text` facets take `{key}.text=…`, text a value
/// contains whatever its case. `except` leaves out one key (the facet being counted).
fn facet_filter(
    collection: &Collection,
    params: &Params,
    bare: bool,
    except: Option<&str>,
    scope: &Scope,
) -> Result<Filter, HttpError> {
    let mut out = Filter {
        signature: scope.signature.clone(),
        ..Filter::default()
    };
    let mut sign = |part: String| {
        if !out.signature.is_empty() {
            out.signature.push('&');
        }
        out.signature.push_str(&part);
    };
    let mut sparql = scope.sparql.clone();
    let mut computed = false;
    // Tests in the facet index when the scope has no filters but those it tests too: a box,
    // tested on the features' boxes and geometries, and graphs, on their named graphs (#868);
    // and a text filter, whose features are found once and tested there (#771). The scope's
    // SPARQL is then those filters' parts alone, in the order `scope_filter` writes them.
    let indexed = scope.sparql
        == [
            scope.window.as_ref().map_or("", |(_, p)| p.as_str()),
            scope.graphs.as_ref().map_or("", |(_, p)| p.as_str()),
            scope.search.as_ref().map_or("", |(_, p)| p.as_str()),
        ]
        .concat();
    let mut tests: Option<Vec<Test>> = indexed.then(Vec::new);
    if let (Some(t), Some((graphs, _))) = (tests.as_mut(), &scope.graphs) {
        t.push(Test::Values {
            key: crate::facet_index::GRAPHS.to_owned(),
            texts: graphs.clone(),
            numbers: HashSet::new(),
            missing: false,
        });
    }
    for (i, facet) in collection.facets.iter().enumerate() {
        if except == Some(facet.key.as_str()) {
            continue;
        }
        // `{key}.missing=true` (#591): the features without a value of it, alone or beside
        // the values or bounds chosen.
        let missing = if facet.text {
            false
        } else {
            let dotted = format!("{}.{}.missing", collection.id, facet.key);
            let bare_name = format!("{}.missing", facet.key);
            match params
                .0
                .iter()
                .find(|(k, _)| *k == dotted || (bare && *k == bare_name))
            {
                None => false,
                Some((_, v)) if v == "true" => true,
                Some((_, v)) => {
                    return Err(HttpError::bad_request(format!(
                        "{bare_name}: {v} is not true"
                    )));
                }
            }
        };
        let absent = || {
            format!(
                "NOT EXISTS {{{} FILTER(BOUND(?facet{i}m)) }}",
                facet.bind("?f", &format!("?facet{i}m"))
            )
        };
        if facet.range {
            let bound = |end: &str| -> Result<Option<String>, HttpError> {
                let dotted = format!("{}.{}.{end}", collection.id, facet.key);
                let bare_name = format!("{}.{end}", facet.key);
                let Some((_, v)) = params
                    .0
                    .iter()
                    .find(|(k, _)| *k == dotted || (bare && *k == bare_name))
                else {
                    return Ok(None);
                };
                range_bound(v, facet.datatype.as_deref())
                    .map(|b| match b.rsplit_once("^^") {
                        // Compared as text, below.
                        Some((text, _)) if facet.mixed_dates => text.to_owned(),
                        _ => b,
                    })
                    .map(Some)
                    .ok_or_else(|| {
                        HttpError::bad_request(format!("{bare_name}: {v} is not a bound of it"))
                    })
            };
            let (min, max) = (bound("min")?, bound("max")?);
            if min.is_none() && max.is_none() {
                if missing {
                    if let Some(t) = tests.as_mut() {
                        t.push(Test::Missing {
                            key: facet.key.clone(),
                        });
                    }
                    sparql.push_str(&format!(" FILTER {}", absent()));
                    computed |= facet.select.is_some();
                    sign(format!("{}.missing", facet.key));
                }
                continue;
            }
            // A number's bound is its text as Rust prints an f64; a date's is quoted.
            let as_number = |b: &Option<String>| match b {
                None => Some(None),
                Some(b) => b.parse::<f64>().ok().map(Some),
            };
            match (tests.as_mut(), as_number(&min), as_number(&max)) {
                (Some(t), Some(lo), Some(hi)) => t.push(Test::Range {
                    key: facet.key.clone(),
                    min: lo,
                    max: hi,
                    missing,
                }),
                _ => tests = None,
            }
            let mut conditions = Vec::new();
            let v = if facet.mixed_dates {
                format!("STR(?facet{i})")
            } else {
                format!("?facet{i}")
            };
            if let Some(min) = &min {
                conditions.push(format!("{v} >= {min}"));
            }
            if let Some(max) = &max {
                // To a day includes the times of that day.
                conditions.push(if facet.mixed_dates {
                    format!("SUBSTR({v}, 1, STRLEN({max})) <= {max}")
                } else {
                    format!("{v} <= {max}")
                });
            }
            if missing {
                sparql.push_str(&format!(
                    " FILTER(EXISTS {{{} FILTER({}) }} || {})",
                    facet.bind("?f", &format!("?facet{i}")),
                    conditions.join(" && "),
                    absent()
                ));
            } else {
                sparql.push_str(&format!(
                    "{} FILTER({})",
                    facet.bind("?f", &format!("?facet{i}")),
                    conditions.join(" && ")
                ));
            }
            computed |= facet.select.is_some();
            sign(format!(
                "{}={}..{}{}",
                facet.key,
                min.unwrap_or_default(),
                max.unwrap_or_default(),
                if missing { ",missing" } else { "" }
            ));
            continue;
        }
        if facet.text {
            // Text the value contains, ignoring case: `{key}.text=…`.
            let dotted = format!("{}.{}.text", collection.id, facet.key);
            let bare_name = format!("{}.text", facet.key);
            let Some((_, needle)) = params
                .0
                .iter()
                .find(|(k, v)| (*k == dotted || (bare && *k == bare_name)) && !v.trim().is_empty())
            else {
                continue;
            };
            let needle = crate::json_string(&needle.trim().to_lowercase());
            tests = None;
            sparql.push_str(&format!(
                " FILTER EXISTS {{{} FILTER(CONTAINS(LCASE(STR(?facet{i})), {needle})) }}",
                facet.bind("?f", &format!("?facet{i}"))
            ));
            computed |= facet.select.is_some();
            sign(format!("{}~{needle}", facet.key));
            continue;
        }
        let dotted = format!("{}.{}", collection.id, facet.key);
        let mut values: Vec<&str> = params
            .0
            .iter()
            .filter(|(k, _)| {
                *k == dotted
                    || (bare
                        && *k == facet.key
                        && !SCOPE_KEYS.contains(&k.as_str())
                        && k != TILE_VERSION_KEY)
            })
            .map(|(_, v)| v.as_str())
            .collect();
        if values.is_empty() {
            if missing {
                if let Some(t) = tests.as_mut() {
                    t.push(Test::Missing {
                        key: facet.key.clone(),
                    });
                }
                sparql.push_str(&format!(" FILTER {}", absent()));
                computed |= facet.select.is_some();
                sign(format!("{}.missing", facet.key));
            }
            continue;
        }
        values.sort_unstable();
        values.dedup();
        if values.len() > MAX_FILTER_VALUES {
            return Err(HttpError::bad_request(format!(
                "More than {MAX_FILTER_VALUES} values of {}",
                facet.key
            )));
        }
        if let Some(t) = tests.as_mut() {
            t.push(Test::Values {
                key: facet.key.clone(),
                texts: values.iter().map(|v| (*v).to_owned()).collect(),
                numbers: values
                    .iter()
                    .filter_map(|v| crate::numbers::plain(v))
                    .collect(),
                missing,
            });
        }
        let texts: Vec<String> = values.iter().map(|v| crate::json_string(v)).collect();
        let same = crate::numbers::one_of(&format!("?facet{i}"), &values);
        if missing {
            sparql.push_str(&format!(
                " FILTER(EXISTS {{{} FILTER({same}) }} || {})",
                facet.bind("?f", &format!("?facet{i}")),
                absent()
            ));
        } else {
            sparql.push_str(&format!(
                "{} FILTER({same})",
                facet.bind("?f", &format!("?facet{i}")),
            ));
        }
        computed |= facet.select.is_some();
        sign(format!(
            "{}={}{}",
            facet.key,
            texts.join(","),
            if missing { ",missing" } else { "" }
        ));
    }
    out.sparql = sparql;
    out.computed = computed;
    out.search = tests
        .is_some()
        .then(|| scope.search.as_ref().map(|(search, _)| search.clone()))
        .flatten();
    out.window = tests
        .is_some()
        .then(|| scope.window.as_ref().map(|(wkt, _)| wkt.clone()))
        .flatten();
    out.tests = tests;
    if except.is_none() {
        let combinations = combinations_of(params)?;
        let dotted = format!("color.{}", collection.id);
        let key = params
            .0
            .iter()
            .find(|(k, _)| *k == dotted || (bare && k == "color"))
            .map(|(_, v)| v.as_str());
        // A key that is no values or range facet is left out, as filters on keys that are no
        // facet are.
        let facet = key.and_then(|key| collection.facets.iter().find(|f| f.key == key && !f.text));
        if let Some(facet) = facet {
            let key = &facet.key;
            if !out.signature.is_empty() {
                out.signature.push('&');
            }
            out.signature.push_str(&format!("color={key}"));
            out.color = Some((facet.bind("?f", "?v"), Carries::of(facet, combinations)));
            out.color_key = Some(key.clone());
            out.computed |= facet.select.is_some();
        }
        // More facets' values, each as a property of its own. Keys that are no values or
        // range facet are left out, as for `color.`.
        let dotted = format!("prop.{}", collection.id);
        let mut keys: Vec<&str> = params
            .0
            .iter()
            .filter(|(k, _)| *k == dotted || (bare && k == "prop"))
            .map(|(_, v)| v.as_str())
            .collect();
        keys.sort_unstable();
        keys.dedup();
        for key in keys {
            let Some(facet) = collection.facets.iter().find(|f| f.key == key && !f.text) else {
                continue;
            };
            out.props.push((
                facet.key.clone(),
                facet.bind("?f", "?v"),
                Carries::of(facet, combinations),
            ));
            out.computed |= facet.select.is_some();
        }
        if !out.props.is_empty() {
            if !out.signature.is_empty() {
                out.signature.push('&');
            }
            let keys: Vec<&str> = out.props.iter().map(|(k, _, _)| k.as_str()).collect();
            out.signature.push_str(&format!("prop={}", keys.join(",")));
        }
        // Else a tile with and one without them would be kept as one.
        let carried = out.color.iter().map(|(_, c)| c);
        if carried
            .chain(out.props.iter().map(|(_, _, c)| c))
            .any(|c| *c == Carries::Combination)
        {
            out.signature.push_str("&combinations");
        }
    }
    Ok(out)
}

/// The value a tile gives a feature with more than one distinct value of a values facet, for
/// `color.` (`value`) and `prop.` alike (#589).
pub(crate) const MIXED: &str = "__mixed__";

/// The value of each of `features` of the facet whose pattern `bind` binds `?v`, as a tile
/// carries it ([`Carries`]).
fn feature_values(
    entry: &Entry,
    features: &[&NamedNode],
    bind: &str,
    carries: Carries,
    timeout: Option<Duration>,
    view: &View,
) -> Result<HashMap<NamedNode, String>, HttpError> {
    let mut out = HashMap::new();
    if features.is_empty() {
        return Ok(out);
    }
    let iris: Vec<String> = features.iter().map(|f| f.to_string()).collect();
    if carries != Carries::Highest {
        // Put together as the facet index's are, so that both draw the same tile.
        let query = format!(
            "SELECT DISTINCT ?f ?v WHERE {{ VALUES ?f {{ {} }}{bind} FILTER(BOUND(?v)) }}",
            iris.join(" ")
        );
        let mut values: HashMap<NamedNode, Vec<Term>> = HashMap::new();
        for row in run(entry, &query, timeout, view)? {
            if let [Some(Term::NamedNode(f)), Some(v)] = row.as_slice() {
                values.entry(f.clone()).or_default().push(v.clone());
            }
        }
        out.extend(values.into_iter().filter_map(|(f, values)| {
            let values: Vec<&Term> = values.iter().collect();
            Some((f, carried_value(&values, carries)?))
        }));
        return Ok(out);
    }
    let query = format!(
        "SELECT ?f (MAX(?v) AS ?value) WHERE {{ VALUES ?f {{ {} }}{bind} FILTER({IS_NUMBER}) }} GROUP BY ?f",
        iris.join(" ")
    );
    for row in run(entry, &query, timeout, view)? {
        if let (Some(Term::NamedNode(f)), Some(v)) = (&row[0], &row[1])
            && let Some(value) = crate::numbers::value_text(v)
        {
            out.insert(f.clone(), value.to_string());
        }
    }
    Ok(out)
}

/// The classes a map coloured by a range facet draws, low to high, the last with no bound:
/// the shape's `tts:colorClasses` when they are 2 to [`RANGE_CLASSES`], else up to that many
/// of one round width over the values from `min` to `max`, as the web UI's map makes them.
fn color_classes(
    shape: &[(Option<f64>, Option<String>)],
    min: Option<f64>,
    max: Option<f64>,
) -> Vec<(Option<f64>, Option<String>)> {
    let last = shape.len().saturating_sub(1);
    let mut classes: Vec<(Option<f64>, Option<String>)> = shape
        .iter()
        .enumerate()
        .filter(|(i, (up_to, _))| *i == last || up_to.is_some())
        .map(|(_, k)| k.clone())
        .collect();
    if classes.len() < 2 || classes.len() > RANGE_CLASSES {
        classes.clear();
        if let (Some(min), Some(max)) = (min, max)
            && min < max
        {
            let raw = (max - min) / 5.0;
            let power = 10f64.powf(raw.log10().floor());
            let width = [1.0, 2.0, 2.5, 5.0, 10.0]
                .iter()
                .map(|m| m * power)
                .find(|w| *w >= raw)
                .unwrap_or(raw);
            let mut up = (min / width).floor() * width + width;
            while up < max && classes.len() < RANGE_CLASSES - 1 {
                // Twelve digits, as the UI rounds them: 0.1 + 0.2 is 0.3.
                let rounded = format!("{up:.11e}").parse().unwrap_or(up);
                classes.push((Some(rounded), None));
                up += width;
            }
        }
        classes.push((None, None));
    }
    if let Some(k) = classes.last_mut() {
        k.0 = None;
    }
    classes
}

/// Most classes `bins=N` asks a range facet for (#590).
const MAX_BINS: usize = 50;

/// `n` classes of even width from `min` to `max`, the last with no bound; one, with none, when
/// the values do not span a range (#590).
fn even_bins(min: Option<f64>, max: Option<f64>, n: usize) -> Vec<(Option<f64>, Option<String>)> {
    let mut classes = Vec::with_capacity(n);
    if let (Some(min), Some(max)) = (min, max)
        && min < max
    {
        let width = (max - min) / n as f64;
        for i in 1..n {
            let up = min + width * i as f64;
            // Twelve digits, as `color_classes` rounds them.
            classes.push((Some(format!("{up:.11e}").parse().unwrap_or(up)), None));
        }
    }
    classes.push((None, None));
    classes
}

/// The classes a range facet's answer counts its features in (#590): those of its
/// `tts:colorClasses` (as the map colours by them), else `bins` of even width, else none.
fn legend(
    facet: &Facet,
    bins: Option<usize>,
    min: Option<f64>,
    max: Option<f64>,
) -> Option<Vec<(Option<f64>, Option<String>)>> {
    if !facet.classes.is_empty() {
        Some(color_classes(&facet.classes, min, max))
    } else {
        bins.map(|n| even_bins(min, max, n))
    }
}

/// How many of `maxima` (each feature's highest number) fall in each of `classes`: up to its
/// bound, inclusive, above the one before, as [`class_sums`] counts them.
fn class_counts(classes: &[(Option<f64>, Option<String>)], maxima: &[f64]) -> Vec<u64> {
    let mut counts = vec![0; classes.len()];
    for &m in maxima {
        let i = classes
            .iter()
            .position(|(up_to, _)| up_to.is_none_or(|u| m <= u))
            .unwrap_or(classes.len().saturating_sub(1));
        if let Some(c) = counts.get_mut(i) {
            *c += 1;
        }
    }
    counts
}

/// `classes` as an answer gives them, each with its `count` when `counts` are given.
fn classes_json(
    classes: &[(Option<f64>, Option<String>)],
    counts: Option<&[u64]>,
) -> serde_json::Value {
    classes
        .iter()
        .enumerate()
        .map(|(i, (up_to, label))| {
            let mut k = serde_json::json!({ "upTo": up_to, "label": label });
            if let Some(n) = counts.and_then(|c| c.get(i)) {
                k["count"] = (*n).into();
            }
            k
        })
        .collect()
}

/// The SELECT expressions that count the features whose highest number `?m` is in each of
/// `classes` (each up to its bound, inclusive, above the one before).
fn class_sums(classes: &[(Option<f64>, Option<String>)]) -> String {
    let bound = |i: usize| classes[i].0.map(|n| format!("{n:?}"));
    (0..classes.len())
        .map(|i| {
            let above = i
                .checked_sub(1)
                .and_then(bound)
                .map(|b| format!("?m > {b}"));
            let up_to = bound(i).map(|b| format!("?m <= {b}"));
            let test = match (above, up_to) {
                (Some(a), Some(u)) => format!("{a} && {u}"),
                (Some(t), None) | (None, Some(t)) => t,
                (None, None) => "true".to_owned(),
            };
            format!("(SUM(IF({test}, 1, 0)) AS ?class{i})")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The filters of every collection besides its facets (#92), as SPARQL over `?f` and their
/// part of the cache key's signature.
#[derive(Default)]
struct Scope {
    sparql: String,
    signature: String,
    /// A filter on the geometry (`bbox`, `area`): it keeps only features with one (#445).
    located: bool,
    /// No filter but `graph`, if any: counts under it are kept as the unfiltered ones are
    /// (#478).
    graphs_only: bool,
    /// The `bbox` window (a CRS84 WKT polygon) and its part of `sparql`: a collection's
    /// [facet index](crate::facet_index) finds the features it meets (#483), and the other
    /// filters are tested on those only.
    window: Option<(String, String)>,
    /// The `q` text filter: the pattern over `?f` that finds the features with every word,
    /// and its part of `sparql`. A tile tests it in the facet index on the features the
    /// pattern finds (#771), rather than read the whole collection with its query.
    search: Option<(matches::Search, String)>,
    /// The `graph` filter: its graphs (bare IRIs) and its part of `sparql`. A tile tests it
    /// in the facet index (#868), on the named graphs each feature has a triple in.
    graphs: Option<(HashSet<String>, String)>,
    /// The `area` filter of a geometry (WKT or an IRI) as a test, and its part of `sparql`:
    /// a collection's facet index finds the features it keeps from their boxes and geometries
    /// (#879), as the window's.
    area: Option<(crate::area::AreaTest, String)>,
    /// Whether there is an `area` of another layer, which only SPARQL tests.
    other_layer: bool,
}

/// The parameters of [`scope_filter`], which a facet of the same key takes only as
/// `{collection}.{key}`.
const SCOPE_KEYS: [&str; 7] = ["bbox", "graph", "q", "area", "rel", "dist", "datetime"];
/// Words of `q` a text filter takes at most.
const SCOPE_WORDS: usize = 8;
/// Graphs a `graph` filter takes at most.
const SCOPE_GRAPHS: usize = 100;

/// The filters of `params` that every collection takes, for its tiles and facets alike (#92):
/// - `bbox=minLon,minLat,maxLon,maxLat` (CRS84): the features with a geometry that meets the
///   box, read through the spatial index, as `bbox` of the OGC API's items;
/// - `graph=IRI`, repeated for several: the features with triples in one of those graphs;
/// - `q=words`: the features with an indexed literal holding every word (full-text, as the
///   map's search box: case and accents aside, the last word as a prefix);
/// - `area`, `rel` and `dist`: the features with a geometry in a relation to an area (#33,
///   [`crate::area`]).
/// - `datetime=instant` or `start/end` (`..` for an open end): the features whose `tts:time`
///   meets it, as `datetime` of the OGC API's items (#37); a collection without `tts:time`
///   keeps all of its features.
///
/// `window`: the tile's area (CRS84 WKT), which bounds the join of an `area=layer:{id}`.
/// `many`: for counts over the whole collection rather than a tile's features.
#[allow(clippy::too_many_arguments)]
fn scope_filter(
    entry: &Entry,
    view: &View,
    collection: &Collection,
    layers: &[Collection],
    window: Option<&str>,
    params: &Params,
    many: bool,
    timeout: Option<Duration>,
) -> Result<Scope, HttpError> {
    let mut out = Scope::default();
    let mut out_located = false;
    let mut out_search = None;
    let mut out_graphs = None;
    // Any filter besides `graph`.
    let mut other = false;
    let mut bbox_window = None;
    let mut area_test = None;
    let mut out_other_layer = false;
    let mut sign = |part: String| {
        if !out.signature.is_empty() {
            out.signature.push('&');
        }
        out.signature.push_str(&part);
    };
    let mut sparql = String::new();
    if let Some(value) = params.get("bbox") {
        let window = crate::ogc::crs84_bbox(value)?;
        let ways = collection.geometry.near(entry, view, "?f", &window);
        // The test beside each way, where the spatial index answers it (#436): after their
        // union it was made on every geometry of the store.
        let meets = format!("FILTER(<{GEOF}sfIntersects>(?scopeW, \"{window}\"^^<{WKT}>))");
        let part = format!(
            " {{ SELECT DISTINCT ?f WHERE {{ {} }} }}",
            ways.filtered("?f", "?scopeW", &meets),
        );
        sparql.push_str(&part);
        sign(format!("bbox={window}"));
        bbox_window = Some((window, part));
        out_located = true;
        other = true;
    }
    if let Some(area) = crate::area::area_filter(
        entry, view, collection, layers, window, params, many, timeout,
    )? {
        sparql.push_str(&area.sparql);
        sign(area.signature);
        out_other_layer = area.test.is_none();
        area_test = area.test.map(|t| (t, area.sparql));
        out_located = true;
        other = true;
    }
    let mut graphs: Vec<&str> = params
        .0
        .iter()
        .filter(|(k, v)| k == "graph" && !v.is_empty())
        .map(|(_, v)| v.as_str())
        .collect();
    if !graphs.is_empty() {
        graphs.sort_unstable();
        graphs.dedup();
        if graphs.len() > SCOPE_GRAPHS {
            return Err(HttpError::bad_request(format!(
                "More than {SCOPE_GRAPHS} graphs"
            )));
        }
        let iris = graphs
            .iter()
            .map(|g| {
                NamedNode::new(*g)
                    .map(|n| n.to_string())
                    .map_err(|e| HttpError::bad_request(format!("graph {g}: {e}")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Each graph by name, not `VALUES ?g … GRAPH ?g`: the id executor answers these on
        // the union default graph too (#437), where the evaluator took 11 s on RINF.
        let each: Vec<String> = iris
            .iter()
            .map(|g| format!("{{ GRAPH {g} {{ ?f ?scopeP ?scopeO }} }}"))
            .collect();
        let part = format!(" FILTER EXISTS {{ {} }}", each.join(" UNION "));
        sparql.push_str(&part);
        sign(format!("graph={}", iris.join(",")));
        let bare = iris.iter().map(|g| g[1..g.len() - 1].to_owned()).collect();
        out_graphs = Some((bare, part));
    }
    if let Some(datetime) = params.get("datetime").filter(|d| !d.is_empty()) {
        // Checked even for a collection without a time, so a wrong value is always a 400.
        let time = collection.time_exists(datetime)?;
        if !time.is_empty() {
            sparql.push_str(&time);
            sign(format!("datetime={datetime}"));
            other = true;
        }
    }
    if let Some(q) = params.get("q") {
        // Words only, as the search box takes them: the index's own syntax stays out. In
        // lower case, as the index finds them: one search, kept and shared, for `Line` and
        // `line` (#935).
        let words: Vec<String> = tripletrail::text::words_as_written(q)
            .take(SCOPE_WORDS)
            .map(str::to_lowercase)
            .collect();
        if let Some((last, rest)) = words.split_last() {
            // The paths of the collection's text facets whose literals hang off another node
            // (#820): a word is found in the feature's own indexed literals, the text facets'
            // own included, or in a literal at the end of one of these.
            // Those of the shape set the dataset was given only: their last property is in
            // the index ([`crate::ogc::index_text_facets`]).
            let indexed = entry.engine.text_properties();
            let paths: Vec<(String, NamedNode)> = collection
                .facets
                .iter()
                .filter_map(crate::ogc::text_facet_step)
                .filter_map(|(before, last)| Some((before?, last)))
                .filter(|(_, last)| indexed.contains(last))
                .collect();
            let word = |i: usize, w: &str| {
                let own = format!("?f <{SEARCH}> \"{w}\" .");
                if paths.is_empty() {
                    return own;
                }
                let mut parts = vec![format!("{{ {own} }}")];
                for (j, (before, last)) in paths.iter().enumerate() {
                    let x = format!("?qText{i}_{j}");
                    parts.push(format!(
                        "{{ {x} <{TEXT_QUERY}> (<{}> \"{w}\") . ?f {before} {x} . }}",
                        last.as_str()
                    ));
                }
                parts.join(" UNION ")
            };
            let searches: Vec<(String, String)> = rest
                .iter()
                .map(String::to_owned)
                .chain([format!("{last}*")])
                .enumerate()
                .map(|(i, w)| {
                    let pattern = word(i, &w);
                    (w, pattern)
                })
                .collect();
            let pattern = searches
                .iter()
                .map(|(_, p)| p.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let part = format!(" {{ SELECT DISTINCT ?f WHERE {{ {pattern} }} }}");
            sparql.push_str(&part);
            out_search = Some((
                matches::Search {
                    pattern,
                    words: searches,
                },
                part,
            ));
            sign(format!("q={}", words.join(" ")));
            other = true;
        }
    }
    out.sparql = sparql;
    out.located = out_located;
    out.graphs_only = !other;
    out.window = bbox_window;
    out.area = area_test;
    out.other_layer = out_other_layer;
    out.search = out_search;
    out.graphs = out_graphs;
    Ok(out)
}

const SEARCH: &str = "http://w3id.org/tripletrail/fn#search";
const TEXT_QUERY: &str = "http://jena.apache.org/text#query";

/// The features of `collection` an `area=layer:{id}` takes (#33): its own filters
/// (`{id}.{key}=…`, never the bare ones), as SPARQL over `?f`, and their signature.
pub(crate) fn layer_selection(
    collection: &Collection,
    params: &Params,
) -> Result<(String, String), HttpError> {
    let filter = facet_filter(collection, params, false, None, &Scope::default())?;
    Ok((filter.sparql, filter.signature))
}

/// A range facet's bound as a SPARQL literal of its datatype: a number for numeric types,
/// a date or time for the others; `None` when `text` is not one.
fn range_bound(text: &str, datatype: Option<&str>) -> Option<String> {
    const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
    let text = text.trim();
    let local = datatype
        .and_then(|d| d.strip_prefix(XSD))
        .unwrap_or("decimal");
    match local {
        "date" | "dateTime" | "dateTimeStamp" | "gYear" | "gYearMonth" | "time" => {
            let ok = !text.is_empty()
                && text.len() <= 40
                && text
                    .chars()
                    .all(|c| c.is_ascii_digit() || "-:+.TZ".contains(c));
            ok.then(|| format!("\"{text}\"^^<{XSD}{local}>"))
        }
        _ => {
            let n: f64 = text.parse().ok()?;
            if n.is_infinite() {
                // As an answer gives the bound of a facet with such a value (#2582).
                let sign = if n > 0.0 { "" } else { "-" };
                return Some(format!("\"{sign}INF\"^^<{XSD}double>"));
            }
            n.is_finite().then(|| format!("{n:?}"))
        }
    }
}

/// Results a map search gives at most, and of one class.
const SEARCH_RESULTS: usize = 20;
const SEARCH_PER_CLASS: usize = 5;
/// Candidates whose geometry a map search looks up at most.
const SEARCH_LOOKUPS: usize = 200;

/// The resources of `classes` with a label that holds every word of `q` (full-text,
/// `tt:search`; the last word as a prefix, for typing; case and accents aside), each
/// once with its class and that label: those with the fewest other words first ("Paris Nord"
/// before "Paris Nord Poste 3"), then by score. From the index's best 2,000 labels.
pub(crate) fn label_matches(
    entry: &Entry,
    classes: &[NamedNode],
    q: &str,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Vec<(NamedNode, NamedNode, String)>, HttpError> {
    // Words only: the search's own syntax and SPARQL's quotes stay out.
    let words: Vec<&str> = tripletrail::text::words_as_written(q).take(8).collect();
    // The index matches any word; a search wants all of them, the last as a prefix.
    let wanted: Vec<String> = tripletrail::text::words(q).take(8).collect();
    if words.is_empty() || wanted.is_empty() || classes.is_empty() {
        return Ok(Vec::new());
    }
    let text = format!("{}*", words.join(" "));
    let has_all = |label: &str| {
        let tokens: Vec<String> = tripletrail::text::words(label).collect();
        let Some((last, rest)) = wanted.split_last() else {
            return false;
        };
        rest.iter().all(|w| tokens.contains(w))
            && tokens.iter().any(|t| t.starts_with(last.as_str()))
    };
    let mut classes: Vec<String> = classes.iter().map(|c| c.to_string()).collect();
    classes.sort();
    classes.dedup();
    let rows = run(
        entry,
        &format!(
            // The index's best 2,000 labels, before the all-words test below: a common first
            // word may push the wanted ones out, which typing more words brings back.
            "SELECT ?f ?c ?score ?label WHERE {{ \
               ?f <http://w3id.org/tripletrail/fn#search> (\"{text}\" ?score ?label 2000) . \
               VALUES ?c {{ {} }} ?f a ?c }} \
             ORDER BY DESC(?score) STR(?f) LIMIT 2000",
            classes.join(" "),
        ),
        timeout,
        view,
    )?;
    let mut candidates: Vec<(usize, usize, NamedNode, NamedNode, String)> = Vec::new();
    let mut taken = std::collections::HashSet::new();
    for (rank, row) in rows.into_iter().enumerate() {
        let (Some(Term::NamedNode(f)), Some(Term::NamedNode(class))) = (&row[0], &row[1]) else {
            continue;
        };
        let label = match &row[3] {
            Some(Term::Literal(l)) => l.value().to_owned(),
            _ => continue,
        };
        if taken.contains(f) || !has_all(&label) {
            continue;
        }
        taken.insert(f.clone());
        let extra = tripletrail::text::words(&label)
            .count()
            .saturating_sub(wanted.len());
        candidates.push((extra, rank, f.clone(), class.clone(), label));
    }
    candidates.sort_by_key(|(extra, rank, ..)| (*extra, *rank));
    Ok(candidates
        .into_iter()
        .map(|(_, _, f, class, label)| (f, class, label))
        .collect())
}

/// `GET /{ds}/tiles/search?q=…`: the map's features whose labels match the words of `q`
/// (full-text, `tt:search`; the last word as a prefix, for typing), best first, each with
/// its collection and the box around its geometries (CRS84) to go to.
fn search(
    entry: &Entry,
    collections: &[Collection],
    q: &str,
    timeout: Option<Duration>,
    view: &View,
) -> Result<serde_json::Value, HttpError> {
    use serde_json::json;
    if collections.is_empty() {
        return Ok(json!({ "results": [] }));
    }
    let classes: Vec<NamedNode> = collections.iter().map(|c| c.class.clone()).collect();
    let candidates = label_matches(entry, &classes, q, timeout, view)?;
    let mut results = Vec::new();
    let mut lookups = 0;
    // At most a few per class, so that a class with many similar labels (the geometries of
    // track sections, say) leaves room for the others.
    let mut per_class: HashMap<NamedNode, usize> = HashMap::new();
    for (f, class, label) in candidates {
        if results.len() == SEARCH_RESULTS {
            break;
        }
        if per_class.get(&class).copied().unwrap_or(0) == SEARCH_PER_CLASS {
            continue;
        }
        // Features without a geometry take no place, but the lookups are bounded.
        if lookups == SEARCH_LOOKUPS {
            break;
        }
        lookups += 1;
        let (f, class) = (&f, &class);
        // The first collection of its class with a geometry for it.
        for c in collections.iter().filter(|c| &c.class == class) {
            // Not of a collection that leaves it out for a more specific one (#448).
            if !c.excludes.is_empty() {
                let (engine, _deadline) =
                    crate::with_deadline(&view.engine(&entry.engine), timeout);
                let query = format!("ASK {{ {} }}", c.members(&f.to_string()));
                if !matches!(
                    engine.query_with_options(&query, view.options()),
                    Ok(tripletrail::oxigraph::sparql::QueryResults::Boolean(true))
                ) {
                    continue;
                }
            }
            let geometries = run(
                entry,
                &format!(
                    "SELECT ?w WHERE {{ {} }} LIMIT 100",
                    c.geometry.pattern(&f.to_string(), "?w")
                ),
                timeout,
                view,
            )?;
            let mut bbox: Option<[f64; 4]> = None;
            for g in geometries {
                let Some([x1, y1, x2, y2]) = g[0]
                    .as_ref()
                    .and_then(|w| crate::lon_lat::lon_lat_box(&entry.engine, w))
                else {
                    continue;
                };
                bbox = Some(match bbox {
                    None => [x1, y1, x2, y2],
                    Some([a, b, c, d]) => [a.min(x1), b.min(y1), c.max(x2), d.max(y2)],
                });
            }
            if let Some(bbox) = bbox {
                results.push(json!({
                    "iri": f.as_str(),
                    "label": crate::ogc::stripped(&label, c.label_strip.as_ref()),
                    "collection": c.id,
                    "bbox": bbox,
                }));
                *per_class.entry(class.clone()).or_default() += 1;
                break;
            }
        }
    }
    Ok(json!({ "results": results }))
}

/// A facet counted in a collection's facet index (#483) over the features at `positions`: a
/// range when its values are all numbers, else its most frequent values; None when the index
/// has not read it.
fn indexed_facet(
    facet: &Facet,
    index: &crate::facet_index::Index,
    positions: &[u32],
    bins: Option<usize>,
    colored: bool,
    view: &View,
) -> Option<serde_json::Value> {
    view.step("facet index", || {
        read_facet(facet, index, positions, bins, colored)
    })
}

fn read_facet(
    facet: &Facet,
    index: &crate::facet_index::Index,
    positions: &[u32],
    bins: Option<usize>,
    colored: bool,
) -> Option<serde_json::Value> {
    use serde_json::json;
    if facet.range {
        if let (Some(span), Some(maxima)) = (
            index.span(&facet.key, positions),
            index.maxima(&facet.key, positions),
        ) {
            // Infinity has no classes of an even width, as in the answer of the queries.
            let ends = [span.min, span.max].map(|n| n.filter(|n| n.is_finite()));
            let mut out = json!({
                "key": facet.key,
                "title": facet.title,
                "range": true,
                "min": span.min.map(bound_json),
                "max": span.max.map(bound_json),
                "count": span.count,
                "withValue": maxima.len(),
            });
            if let Some(unit) = &facet.unit {
                out["unit"] = unit.clone().into();
            }
            if facet.is_year() {
                out["year"] = true.into();
            }
            if let Some(n) = facet.color_by {
                out["colorBy"] = n.into();
            }
            // The map coloured by it: its legend, as the tiles colour each feature by its
            // highest number (#880). Else the classes of its legend or of `bins`.
            let classes = if colored {
                Some(color_classes(&facet.classes, ends[0], ends[1]))
            } else {
                legend(facet, bins, ends[0], ends[1])
            };
            if let Some(classes) = classes {
                out["classes"] = classes_json(&classes, Some(&class_counts(&classes, &maxima)));
            }
            return Some(out);
        }
    } else if let Some(counted) = index.values(&facet.key, positions, FACET_VALUES + 1) {
        return Some(values_out(facet, &counted.values));
    }
    None
}

/// The facet whose own filters its counts leave out: itself, or with `filtered=true` none, so
/// that the counts are those of the features drawn (#2423).
fn left_out<'a>(facet: &'a Facet, params: &Params) -> Option<&'a str> {
    (params.get("filtered") != Some("true")).then_some(facet.key.as_str())
}

/// What a facets answer was counted from, for its measures (#591).
struct Kept {
    index: Arc<crate::facet_index::Index>,
    /// The positions of the features its filters keep.
    all: Vec<u32>,
    /// Those kept for a facet with filters of its own, by the signature of the others' (#2369).
    others: Mutex<Vec<(String, Vec<u32>)>>,
}

/// What `measure=` and `missing=true` add to the facets (#591, decision record 0010).
#[derive(Clone, Copy, PartialEq)]
struct Measure {
    /// `missing=true`: each facet's `missing`, the features without a value of it.
    missing: bool,
    /// `measure=length`: `km` beside every count, the length of the features' lines.
    length: bool,
    /// `combinations=true`: each values facet's `combinations`, as the tiles carry them (#2369).
    combinations: bool,
}

/// The measures `measure=` takes, a comma-separated list of them.
const MEASURES: [&str; 1] = ["length"];

/// Reads `measure=` and `missing=`, and refuses another `filtered=` than `true`.
fn measure_of(params: &Params) -> Result<Option<Measure>, HttpError> {
    let mut out = Measure {
        missing: false,
        length: false,
        combinations: combinations_of(params)?,
    };
    if let Some(list) = params.get("measure") {
        for m in list.split(',').map(str::trim) {
            match m {
                "length" => out.length = true,
                other => {
                    return Err(HttpError::bad_request(format!(
                        "measure: {other} is none of {}",
                        MEASURES.join(", ")
                    )));
                }
            }
        }
    }
    if let Some(other) = params.get("filtered").filter(|v| *v != "true") {
        return Err(HttpError::bad_request(format!(
            "filtered: {other} is not true"
        )));
    }
    match params.get("missing") {
        None => {}
        Some("true") => out.missing = true,
        Some(other) => {
            return Err(HttpError::bad_request(format!(
                "missing: {other} is not true"
            )));
        }
    }
    Ok((out.missing || out.length || out.combinations).then_some(out))
}

/// The `combinations` of a values facet with the part `out` of the answer (#2369): the
/// [`FACET_VALUES`] most frequent texts that the tiles carry, each with its values, and whether
/// there are more. None when `index` does not hold the facet.
fn combinations(
    out: &serde_json::Value,
    index: &crate::facet_index::Index,
    key: &str,
    positions: &[u32],
    lengths: bool,
    current: bool,
) -> Option<(Vec<serde_json::Value>, bool)> {
    use serde_json::json;
    // With one value each at most, the combinations are the values, which are counted already:
    // most of RINF's facets, each a pass over the running tracks otherwise.
    if current && out["more"] == false && index.one_value_each(key) {
        let of_values: Option<Vec<serde_json::Value>> = out["values"].as_array().and_then(|vs| {
            vs.iter()
                .map(|v| {
                    let value = v["value"].as_str()?;
                    let text = together(&[value.into()]).filter(|t| t != MIXED)?;
                    let mut c =
                        json!({ "value": text, "values": values_in(&text), "count": v["count"] });
                    if lengths {
                        c["km"] = v["km"].clone();
                    }
                    Some(c)
                })
                .collect()
        });
        if let Some(found) = of_values {
            return Some((found, false));
        }
    }
    // By their text: two terms can have one, such as `160` and `"160"`.
    let mut by_text: HashMap<String, (u64, f64)> = HashMap::new();
    for (values, (n, metres)) in index.sets(key, positions, lengths)? {
        if let Some(text) = combination(values) {
            let at = by_text.entry(text).or_default();
            at.0 += n;
            at.1 += metres;
        }
    }
    let mut found: Vec<(String, (u64, f64))> = by_text.into_iter().collect();
    found.sort_unstable_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
    let more = found.len() > FACET_VALUES;
    let found = found
        .into_iter()
        .take(FACET_VALUES)
        .map(|(text, (n, metres))| {
            let mut c = json!({ "value": text, "values": values_in(&text), "count": n });
            if lengths {
                c["km"] = km(metres);
            }
            c
        })
        .collect();
    Some((found, more))
}

/// The values of a [`combination`], to be labelled by [`label_values`]; null for [`MIXED`].
fn values_in(text: &str) -> serde_json::Value {
    let Some(inner) = text
        .strip_prefix(BETWEEN)
        .and_then(|t| t.strip_suffix(BETWEEN))
    else {
        return serde_json::Value::Null;
    };
    inner
        .split(BETWEEN)
        .map(|value| serde_json::json!({ "value": value, "label": null }))
        .collect()
}

/// Kilometres from metres, to the metre.
fn km(metres: f64) -> serde_json::Value {
    serde_json::json!(metres.round() / 1000.0)
}

/// The facets of [`counted_facets`], and with `missing=true` (#591) each facet's `missing` (the
/// features its own filters keep that have no value of it, `{key}.missing=true`) and, with
/// `measure=length`, `km` beside each value's count, the missing count and the answer's
/// `features`: the geodesic length of the lines of those features' drawn geometries, which
/// the collection's facet index holds; one the warm-up has not made yet is made then. Without
/// one (for geometries outside CRS84, a preview, or while the collections are made again
/// after a write) each `km` is null, and `missing` is counted by a query.
#[allow(clippy::too_many_arguments)]
fn facet_counts(
    entry: &Entry,
    collection: &Collection,
    layers: &[Collection],
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
    version: Option<crate::ogc::DataVersion>,
    stale_for: Option<crate::ogc::DataVersion>,
    warming: bool,
) -> Result<serde_json::Value, HttpError> {
    let measure = measure_of(params)?;
    let mut used = None;
    // Steps of the request (#885): each holds the time of the queries it runs.
    let mut answer = view.step("count facets", || {
        counted_facets(
            entry, collection, layers, params, timeout, view, version, stale_for, warming,
            &mut used,
        )
    })?;
    if let Some(measure) = measure {
        view.step("measure", || {
            measure_facets(
                &mut answer,
                measure,
                used,
                entry,
                collection,
                layers,
                params,
                timeout,
                view,
                version,
                stale_for,
            )
        })?;
    }
    Ok(answer)
}

#[allow(clippy::too_many_arguments)]
fn measure_facets(
    answer: &mut serde_json::Value,
    measure: Measure,
    used: Option<Kept>,
    entry: &Entry,
    collection: &Collection,
    layers: &[Collection],
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
    version: Option<crate::ogc::DataVersion>,
    stale_for: Option<crate::ogc::DataVersion>,
) -> Result<(), HttpError> {
    let members = collection.members("?f");
    let scope = scope_filter(entry, view, collection, layers, None, params, true, timeout)?;
    let all = facet_filter(collection, params, true, None, &scope)?;
    // Unfiltered (or under a graph alone), as the counts themselves are kept: kept for the
    // data version. Measuring RINF's 289,389 running tracks takes about 0.2 s.
    let kept_as = version
        .filter(|_| {
            answer["stale"] != true
                && scope.graphs_only
                && all.signature == scope.signature
                && all.color_key.is_none()
                && params.get("bins").is_none()
        })
        .map(|v| {
            (
                entry.id,
                view.fingerprint(),
                v,
                format!(
                    "{}\n{}\n{}",
                    collection.id,
                    scope.signature,
                    u8::from(measure.missing)
                        + 2 * u8::from(measure.length)
                        + 4 * u8::from(measure.combinations)
                ),
            )
        });
    if let Some(key) = &kept_as
        && let Some(kept) = entry
            .map
            .tiles
            .measured
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
    {
        *answer = kept.clone();
        return Ok(());
    }
    let result = measure_answer(
        answer, measure, used, entry, collection, params, timeout, view, version, stale_for,
        &members, &scope, &all,
    );
    // Not with a computed facet that failed: it may have its values from the index next time
    // (#2193).
    if result.is_ok()
        && !has_failure(answer)
        && let Some(key) = kept_as
    {
        let mut kept = entry
            .map
            .tiles
            .measured
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        kept.retain(|k, _| k.0 != key.0 || k.2 == key.2);
        if kept.len() >= UNFILTERED_KEPT {
            kept.clear();
        }
        kept.insert(key, answer.clone());
    }
    result
}

/// The measures of [`measure_facets`], added to `answer`.
#[allow(clippy::too_many_arguments)]
fn measure_answer(
    answer: &mut serde_json::Value,
    measure: Measure,
    used: Option<Kept>,
    entry: &Entry,
    collection: &Collection,
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
    version: Option<crate::ogc::DataVersion>,
    stale_for: Option<crate::ogc::DataVersion>,
    members: &str,
    scope: &Scope,
    all: &Filter,
) -> Result<(), HttpError> {
    use serde_json::json;
    // The index the counts were taken from, as `counted_facets` finds it.
    let index = version
        .and_then(|v| crate::facet_index::of(entry, view, v, &collection.id))
        .or_else(|| {
            let now = stale_for?;
            crate::facet_index::of(entry, view, now, &collection.id)
                .or_else(|| {
                    crate::facet_index::before(entry, view, now, &collection.id).map(|(_, i)| i)
                })
                .filter(|i| i.covers(collection))
        })
        .or_else(|| {
            // Not made yet (the warm-up has not come to it): made now, and kept for the
            // warm-up and the next requests, as the warm-up makes it. Only one build of it
            // runs (#628): while the warm-up or another request makes it, this one waits for
            // that index, and counts without one if it is not made in time.
            let version = version?;
            let deadline = std::time::Instant::now() + timeout.unwrap_or(Duration::from_secs(60));
            let left = || {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                (!left.is_zero()).then_some(left)
            };
            let Some(_making) = crate::facet_index::making(entry, view, &collection.id, left()?)
            else {
                return crate::facet_index::of(entry, view, version, &collection.id);
            };
            if let Some(made) = crate::facet_index::of(entry, view, version, &collection.id) {
                return Some(made);
            }
            let made = crate::facet_index::make(entry, collection, left, view).ok()?;
            crate::facet_index::keep(entry, view, version, &collection.id, made);
            crate::facet_index::of(entry, view, version, &collection.id)
        })
        .filter(|i| i.has_boxes());
    let lengths = measure.length;
    let Some(index) = index else {
        // Counted by a query each, without lengths.
        let drawn = format!(
            " FILTER EXISTS {{ {} }}",
            collection.geometry.pattern("?f", "?w")
        );
        let mut missing: Vec<Option<u64>> = Vec::new();
        for facet in &collection.facets {
            if facet.text {
                missing.push(None);
                continue;
            }
            if !measure.missing {
                missing.push(Some(0));
                continue;
            }
            let other = facet_filter(collection, params, true, left_out(facet, params), scope)?;
            let rows = run(
                entry,
                &format!(
                    "SELECT (COUNT(DISTINCT ?f) AS ?n) WHERE {{ {members}{}{drawn} FILTER NOT EXISTS {{{} FILTER(BOUND(?ttMissing)) }} }}",
                    other.sparql,
                    facet.bind("?f", "?ttMissing"),
                ),
                capped(timeout, facet.select.is_some() || other.computed),
                view,
            )?;
            missing.push(Some(match rows.first().and_then(|r| r.first()) {
                Some(Some(Term::Literal(l))) => l.value().parse().unwrap_or(0),
                _ => 0,
            }));
        }
        for (facet, missing) in collection.facets.iter().zip(missing) {
            let Some(n) = missing else { continue };
            let Some(out) = answer["facets"]
                .as_array_mut()
                .and_then(|fs| fs.iter_mut().find(|f| f["key"] == facet.key.as_str()))
            else {
                continue;
            };
            if out.get("error").is_some() {
                continue;
            }
            if measure.combinations && !facet.range {
                out["combinations"] = serde_json::Value::Null;
            }
            if measure.missing {
                out["missing"] = json!({ "count": n });
            }
            if lengths {
                if measure.missing {
                    out["missing"]["km"] = serde_json::Value::Null;
                }
                if let Some(values) = out.get_mut("values").and_then(|v| v.as_array_mut()) {
                    for v in values {
                        v["km"] = serde_json::Value::Null;
                    }
                }
            }
        }
        if lengths {
            answer["km"] = serde_json::Value::Null;
        }
        return Ok(());
    };
    // Not on an index of the data before a write: the filters are tested on the data as it is.
    let current = version
        .and_then(|v| crate::facet_index::of(entry, view, v, &collection.id))
        .is_some_and(|i| Arc::ptr_eq(&i, &index));
    // The drawn features a filter keeps, by position in the index.
    let kept = |filter: &Filter| -> Result<Vec<u32>, HttpError> {
        if filter.sparql.is_empty() {
            return Ok(index.drawn_positions());
        }
        // Tested in the index where it can, as the counts are (#1544): a query of each facet with
        // filters of its own took twice as long as all the counts (#2369).
        if current && filter.search.is_none() {
            let base = match &scope.window {
                Some((window, _)) => index.in_window(window).map(|mut met| {
                    met.retain(|&i| index.is_drawn(i));
                    met
                }),
                None => Some(index.drawn_positions()),
            };
            if let Some(kept) = base.and_then(|base| kept_in_index(&index, &base, None, filter)) {
                return Ok(kept);
            }
        }
        let mut only = String::new();
        let mut sparql = filter.sparql.as_str();
        if let Some((window, part)) = &scope.window
            && filter.sparql.contains(part.as_str())
            && let Some(met) = index.in_window(window)
        {
            if filter.sparql.len() == part.len() || met.is_empty() {
                return Ok(met.into_iter().filter(|&i| index.is_drawn(i)).collect());
            }
            if met.len() <= KEPT_INDEXED_WINDOW {
                let names: Vec<String> = met.iter().map(|&i| index.name(i)).collect();
                only = format!("VALUES ?f {{ {} }} ", names.join(" "));
                sparql = "";
            }
        }
        let rest;
        if sparql.is_empty() && !only.is_empty() {
            rest = filter.sparql.replacen(
                scope.window.as_ref().map_or("", |(_, p)| p.as_str()),
                "",
                1,
            );
            sparql = &rest;
        }
        let rows = run(
            entry,
            &format!("SELECT DISTINCT ?f WHERE {{ {only}{members}{sparql} }}"),
            capped(timeout, filter.computed),
            view,
        )?;
        let mut out = index.positions(rows.iter().filter_map(|r| match r.first() {
            Some(Some(Term::NamedNode(n))) => Some(n.as_str()),
            _ => None,
        }));
        out.retain(|&i| index.is_drawn(i));
        Ok(out)
    };
    // Those `counted_facets` found already, in the same index, are not looked up again.
    let used = used.filter(|used| Arc::ptr_eq(&used.index, &index));
    let drawn = |mut positions: Vec<u32>| {
        positions.retain(|&i| index.is_drawn(i));
        positions
    };
    let (kept_all, mut others) = match used {
        Some(used) => (
            drawn(used.all),
            used.others.into_inner().unwrap_or_else(|e| e.into_inner()),
        ),
        None => (kept(all)?, Vec::new()),
    };
    if lengths {
        answer["km"] = km(index.metres(&kept_all));
    }
    // The features of the facets with filters of their own, and the facets to combine: each its
    // place in the answer, its key and which of those features (None for `kept_all`).
    let mut own: Vec<Vec<u32>> = Vec::new();
    let mut combined: Vec<(usize, &str, Option<usize>)> = Vec::new();
    for facet in collection.facets.iter().filter(|f| !f.text) {
        if facet.range && !lengths && !measure.missing {
            continue;
        }
        let Some(at) = answer["facets"].as_array().and_then(|fs| {
            fs.iter()
                .position(|f| f["key"] == facet.key.as_str() && f.get("error").is_none())
        }) else {
            continue;
        };
        let other = facet_filter(collection, params, true, left_out(facet, params), scope)?;
        let among = (other.signature != all.signature).then_some(own.len());
        if among.is_some() {
            own.push(
                match others.iter().position(|(s, _)| *s == other.signature) {
                    Some(at) => drawn(others.swap_remove(at).1),
                    None => kept(&other)?,
                },
            );
        }
        let positions = among.map_or(&kept_all, |i| &own[i]);
        if measure.combinations && !facet.range {
            combined.push((at, &facet.key, among));
        }
        let out = &mut answer["facets"][at];
        if !lengths && !measure.missing {
            continue;
        }
        let Some(measured) = index.measured(&facet.key, positions) else {
            // A computed facet the index could not read: its own query, and no lengths.
            if lengths && let Some(values) = out.get_mut("values").and_then(|v| v.as_array_mut()) {
                for v in values {
                    v["km"] = serde_json::Value::Null;
                }
            }
            if !measure.missing {
                continue;
            }
            let rows = run(
                entry,
                &format!(
                    "SELECT (COUNT(DISTINCT ?f) AS ?n) WHERE {{ {members}{} FILTER EXISTS {{ {} }} FILTER NOT EXISTS {{{} FILTER(BOUND(?ttMissing)) }} }}",
                    other.sparql,
                    collection.geometry.pattern("?f", "?w"),
                    facet.bind("?f", "?ttMissing"),
                ),
                capped(timeout, facet.select.is_some() || other.computed),
                view,
            )?;
            let n: u64 = match rows.first().and_then(|r| r.first()) {
                Some(Some(Term::Literal(l))) => l.value().parse().unwrap_or(0),
                _ => 0,
            };
            out["missing"] = json!({ "count": n });
            if lengths {
                out["missing"]["km"] = serde_json::Value::Null;
            }
            continue;
        };
        if measure.missing {
            out["missing"] = json!({ "count": measured.missing.0 });
            if lengths {
                out["missing"]["km"] = km(measured.missing.1);
            }
        }
        if lengths {
            // By the value's text, as the answer lists it: only the values it lists.
            let mut metres: HashMap<String, f64> = out
                .get("values")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .filter_map(|v| Some((v["value"].as_str()?.to_owned(), 0.0)))
                .collect();
            for (term, (_, m)) in &measured.values {
                let Some(text) = crate::numbers::value_text(term) else {
                    continue;
                };
                if let Some(at) = metres.get_mut(text.as_ref()) {
                    *at += m;
                }
            }
            if let Some(values) = out.get_mut("values").and_then(|v| v.as_array_mut()) {
                for v in values {
                    let m = v["value"].as_str().and_then(|t| metres.get(t)).copied();
                    v["km"] = km(m.unwrap_or(0.0));
                }
            }
        }
    }
    // Once the values have their lengths, on a few threads as the counts: they are a pass over
    // the features for each facet with several values.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found = Mutex::new(Vec::new());
    std::thread::scope(|threads| {
        for _ in 0..combined.len().min(PARALLEL) {
            threads.spawn(|| {
                while let Some(&(at, key, among)) =
                    combined.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let positions = among.map_or(&kept_all, |i| &own[i]);
                    let out = &answer["facets"][at];
                    let of = combinations(out, &index, key, positions, lengths, current);
                    lock(&found).push((at, of));
                }
            });
        }
    });
    for (at, of) in found.into_inner().unwrap_or_else(|e| e.into_inner()) {
        let out = &mut answer["facets"][at];
        match of {
            Some((of, more)) => {
                out["combinations"] = of.into();
                out["moreCombinations"] = more.into();
            }
            None => out["combinations"] = serde_json::Value::Null,
        }
    }
    Ok(())
}

/// `GET /{ds}/tiles/facets/{collection}`: the features of the collection that the facet
/// filters in `params` keep, and per `tts:Facet-Values` facet its most frequent values with
/// how many of those features have each, under the filters of the other facets (so a facet
/// shows what choosing another of its values would give), or under all of them with
/// `filtered=true`. A computed facet (`tts:select`)
/// gets at most [`COMPUTED_TIMEOUT`], and its failure is remembered for the data version
/// (`version`, None for a preview or while collections are made again): the map asks again
/// on every filter change, and would otherwise wait the whole time again each time.
/// `warming`: called by [`warm`], whose counts under a graph filter alone are kept for the
/// data version (#478); a request's are not.
/// The features a box or an area keeps (None when the index cannot tell), and that filter's
/// part of the scope's SPARQL.
type Located = (Option<Vec<u32>>, String);

/// The features of the scope's box, or else of its area of a geometry (#879), as `index` finds
/// them (None when it cannot), with that filter's part of the scope's SPARQL; None without
/// either filter. An area's test ends at `deadline` (#879).
fn located_in(
    index: &crate::facet_index::Index,
    scope: &Scope,
    deadline: Option<std::time::Instant>,
) -> Result<Option<Located>, HttpError> {
    Ok(match (&scope.window, &scope.area) {
        (Some((window, part)), _) => Some((index.in_window(window), part.clone())),
        (None, Some((test, part))) => Some((index.related(test, deadline)?, part.clone())),
        _ => None,
    })
}

#[allow(clippy::too_many_arguments)]
fn counted_facets(
    entry: &Entry,
    collection: &Collection,
    layers: &[Collection],
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
    version: Option<crate::ogc::DataVersion>,
    stale_for: Option<crate::ogc::DataVersion>,
    warming: bool,
    used: &mut Option<Kept>,
) -> Result<serde_json::Value, HttpError> {
    use serde_json::json;
    let members = collection.members("?f");
    // Only the features the map draws (and the OGC API serves): those with a geometry.
    let mut drawn = format!(
        " FILTER EXISTS {{ {} }}",
        collection.geometry.pattern("?f", "?w")
    );
    let scope = scope_filter(entry, view, collection, layers, None, params, true, timeout)?;
    let all = facet_filter(collection, params, true, None, &scope)?;
    // Even classes with counts for the range facets without `tts:colorClasses` (#590).
    let bins = match params.get("bins") {
        None => None,
        Some(b) => Some(
            b.parse::<usize>()
                .ok()
                .filter(|n| (2..=MAX_BINS).contains(n))
                .ok_or_else(|| {
                    HttpError(400, format!("bins must be a number from 2 to {MAX_BINS}"))
                })?,
        ),
    };
    // The unfiltered counts are kept for the data version (#258): the warm-up counts them, and
    // the first visitor's map is answered from them whatever the result cache let go since.
    // So are those of a named graph (#478), which the warm-up counts too: RINF Atlas shows one
    // country's railway at a time, and its 31 collections' facets took 4 to 9 s to count.
    let plain = scope.graphs_only
        && all.signature == scope.signature
        && all.color_key.is_none()
        && bins.is_none();
    let kept_as = if scope.signature.is_empty() {
        collection.id.clone()
    } else {
        format!("{}\n{}", collection.id, scope.signature)
    };
    let unfiltered = version
        .filter(|_| plain)
        .map(|v| (entry.id, view.fingerprint(), v, kept_as.clone()));
    if let Some(key) = &unfiltered
        && let Some(counts) = entry
            .map
            .tiles
            .unfiltered
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
    {
        return Ok(counts.clone());
    }
    // After a write, until the map is warmed again for it (#438): the counts of the version
    // before, marked stale, instead of counting every facet of every collection again while
    // the visitor waits (30 s for RINF's 31 collections). Only with the same shapes.
    if plain
        && let Some(now) = stale_for
        && let Some((counted_on, counts)) = entry
            .map
            .tiles
            .previous
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(entry.id, view.fingerprint(), kept_as.clone()))
        && counted_on.1 == now.1
        && counted_on.0 < now.0
    {
        let mut counts = counts.clone();
        counts["stale"] = true.into();
        return Ok(counts);
    }
    // After a write, until the collections are made again: a window alone is answered from
    // this version's facet index once the warm-up brought it up to date (#508), and until
    // then (#501) from the index of the version before, boxes, edge geometries and values
    // alike, marked stale as the unfiltered counts are (#438). Its features' query per facet
    // took 0.8 to 4 s for RINF Atlas's 31 collections, for the 5 minutes of the warm-up.
    if let Some(now) = stale_for
        && let Some((window, part)) = &scope.window
        && all.sparql.len() == part.len()
        && all.color_key.is_none()
        && version
            .and_then(|v| crate::facet_index::of(entry, view, v, &collection.id))
            .is_none()
        && let Some((before, stale)) = crate::facet_index::of(entry, view, now, &collection.id)
            .map(|i| (i, false))
            .or_else(|| {
                crate::facet_index::before(entry, view, now, &collection.id).map(|(_, i)| (i, true))
            })
        && before.covers(collection)
        && let Some(met) = before.in_window(window)
    {
        let facets: Option<Vec<serde_json::Value>> = collection
            .facets
            .iter()
            .map(|facet| {
                if facet.text {
                    Some(json!({ "key": facet.key, "title": facet.title, "text": true }))
                } else {
                    indexed_facet(facet, &before, &met, bins, false, view)
                }
            })
            .collect();
        if let Some(facets) = facets {
            let query = format!(
                "SELECT ?f (SAMPLE(?g) AS ?geometry) WHERE {{\n  {members}\n  {}\n {}\n}}\nGROUP BY ?f\nLIMIT 1000\n",
                collection.geometry.pattern("?f", "?g"),
                all.sparql,
            );
            let mut answer = json!({
                "collection": collection.id,
                "features": met.len(),
                "unlocated": null,
                "facets": facets,
                "query": query,
            });
            if stale {
                answer["stale"] = true.into();
            }
            return Ok(answer);
        }
    }
    // The request's query memory, shared by the queries below, of which up to [`PARALLEL`]
    // facets and the features without a geometry run at once (#771).
    // Without a filter, a colour or `bins=` changes only the range facets they give classes:
    // the rest is the counts kept for this data version, which the warm-up made, and those
    // facets are counted in the facet index over every feature the map draws (#880). Their
    // queries ran out of memory on RINF's 289,389 running tracks; counting all 40 of their
    // facets again in the index took 0.3 s.
    let kept_plain: Option<serde_json::Value> = version
        .filter(|_| all.sparql.is_empty() && scope.graphs_only && !scope.located)
        .and_then(|v| {
            entry
                .map
                .tiles
                .unfiltered
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&(entry.id, view.fingerprint(), v, kept_as.clone()))
                .cloned()
        });
    if let Some(mut answer) = kept_plain.clone()
        && let Some(index) = version
            .and_then(|v| crate::facet_index::of(entry, view, v, &collection.id))
            .filter(|i| i.has_boxes() && i.covers(collection))
        && let Some(facets) = answer["facets"].as_array_mut()
        && facets.len() == collection.facets.len()
    {
        let mut positions: Option<Vec<u32>> = None;
        let mut all_counted = true;
        for (slot, facet) in facets.iter_mut().zip(&collection.facets) {
            let colored = all.color_key.as_deref() == Some(facet.key.as_str());
            if !facet.range || slot["key"] != facet.key.as_str() {
                continue;
            }
            if !colored && (bins.is_none() || !facet.classes.is_empty()) {
                continue;
            }
            let positions = positions.get_or_insert_with(|| index.located_positions());
            match indexed_facet(facet, &index, positions, bins, colored, view) {
                Some(out) => *slot = out,
                None => {
                    all_counted = false;
                    break;
                }
            }
        }
        if all_counted {
            if let Some(positions) = positions {
                *used = Some(Kept {
                    index: Arc::clone(&index),
                    all: positions,
                    others: Mutex::default(),
                });
            }
            return Ok(answer);
        }
    }
    // A box's features found from their boxes in this version's facet index, when the index
    // answers the box (the box alone, or few enough features to test the other filters on).
    // An area of a geometry the same way, from the boxes and the geometries the index holds
    // (#879): its query took 3 s for a polygon over RINF's operational points, and 7 s for
    // the tracks within 2 km of a point. With the part of the scope's SPARQL it answers.
    let deadline = timeout.map(|t| std::time::Instant::now() + t);
    let current = version
        .and_then(|v| crate::facet_index::of(entry, view, v, &collection.id))
        .filter(|i| i.has_boxes() && i.covers(collection));
    let located_met: Option<(Arc<crate::facet_index::Index>, Vec<u32>, String)> = match current {
        Some(index) => match located_in(&index, &scope, deadline)? {
            Some((Some(met), part))
                if all.sparql.len() == part.len() || met.len() <= KEPT_INDEXED_WINDOW =>
            {
                Some((index, met, part))
            }
            _ => None,
        },
        None => None,
    };
    // The features and those without a geometry, too, are the kept counts' (#880): their two
    // queries took 2 s on RINF's running tracks. Under a box (or an area, #879) the facet index
    // answers, they are not counted (#887): the answer does not show them, and their queries made every box's
    // facets of RINF's running tracks take 1.5 s after a start, against 30 ms once a write had
    // left them out. A box counted with queries still runs them, as its few features without a
    // geometry are then named in place of the geometry test in each query (#946).
    let kept_counts: Option<(u64, u64)> = kept_plain
        .or_else(|| {
            located_met.as_ref()?;
            let v = version?;
            entry
                .map
                .tiles
                .unfiltered
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&(entry.id, view.fingerprint(), v, collection.id.clone()))
                .cloned()
        })
        .and_then(|counts| Some((counts["features"].as_u64()?, counts["unlocated"].as_u64()?)));
    let view = &view.share(PARALLEL + 1);
    let number = |t: &Option<Term>| match t {
        Some(Term::Literal(l)) => l.value().parse::<u64>().unwrap_or(0),
        _ => 0,
    };
    let count = |filter: &Filter, drawn: &str| -> Result<u64, HttpError> {
        let rows = run(
            entry,
            &format!(
                "SELECT (COUNT(DISTINCT ?f) AS ?n) WHERE {{ {members}{}{drawn} }}",
                filter.sparql
            ),
            capped(timeout, filter.computed),
            view,
        )?;
        Ok(rows.first().map_or(0, |r| number(&r[0])))
    };
    // The test is left out of the facet queries when every instance has a geometry, and
    // replaced by the few that have none when they are few: on a path with alternatives it
    // costs as much as the count itself, in each facet's query (#139, RINF tracks whose
    // geometry is their own or their section's; #946, 14 of RINF's 408,033 running tracks
    // without one made the first facets take 48 s). Both queries are cached across filters.
    let none = Filter::default();
    let total = match kept_counts {
        Some((features, unlocated)) => features + unlocated,
        None => count(&none, "")?,
    };
    // Distinct: a feature typed in several graphs is one feature, as the counts have it.
    // Kept for the data version (#879): they are the same whatever the filters.
    let undrawn_key = version.map(|v| (entry.id, view.fingerprint(), v, collection.id.clone()));
    let kept_undrawn = undrawn_key
        .as_ref()
        .and_then(|key| lock(&entry.map.tiles.undrawn).get(key).cloned());
    let named: Option<Vec<String>> = match (kept_counts, kept_undrawn) {
        // Not named: `drawn` keeps its test, for the facets still counted with queries.
        (Some(_), _) => None,
        (None, Some(kept)) => kept.as_ref().clone(),
        // In order: the id executor reads the few without one then, where under a limit alone
        // the evaluator tests each feature (#889: 0.05 s instead of 0.3 for 313,280 signals).
        (None, None) => {
            let undrawn = run(
                entry,
                &format!(
                    "SELECT DISTINCT ?f WHERE {{ {members} FILTER NOT EXISTS {{ {} }} }} ORDER BY ?f LIMIT {}",
                    collection.geometry.pattern("?f", "?w"),
                    UNDRAWN_NAMED + 1
                ),
                timeout,
                view,
            )?;
            let named: Option<Vec<String>> = (undrawn.len() <= UNDRAWN_NAMED)
                .then(|| {
                    undrawn
                        .iter()
                        .map(|r| match r.first() {
                            Some(Some(Term::NamedNode(n))) => Some(format!("<{}>", n.as_str())),
                            _ => None,
                        })
                        .collect()
                })
                .flatten();
            if let Some(key) = undrawn_key {
                let mut kept = lock(&entry.map.tiles.undrawn);
                // The dataset's older data versions are answered no more.
                kept.retain(|k, _| k.0 != key.0 || k.2 == key.2);
                if kept.len() >= UNFILTERED_KEPT {
                    kept.clear();
                }
                kept.insert(key, Arc::new(named.clone()));
            }
            named
        }
    };
    let undrawn_named = named.clone();
    let drawable = match named {
        Some(named) => {
            drawn = if named.is_empty() {
                String::new()
            } else {
                format!(" MINUS {{ VALUES ?f {{ {} }} }}", named.join(" "))
            };
            total.saturating_sub(named.len() as u64)
        }
        None => match kept_counts {
            Some((features, _)) => features,
            None => count(&none, &drawn)?,
        },
    };
    // The features the filters keep, by name when they are few (#257): the other facets count
    // over them, rather than each testing the filters on every feature of the class again (a
    // rolled-up filter walks a path for each section of line). None kept, they count nothing.
    // More of them under a graph filter alone (#478): testing it on every feature of the class
    // in each facet's query took 4 to 9 s for the 31 collections of one of RINF's countries,
    // when the 6,830 running tracks of one were 2,000 too many to name.
    let named_up_to = if scope.graphs_only {
        KEPT_NAMED_IN_GRAPHS
    } else {
        KEPT_NAMED
    };
    // With the collection's facet values in memory (#483), the facets not filtered count over
    // the kept features there, however many: then they are all read.
    // After a write, until the warm-up made this version's index (#559): the index made for
    // this data version already, or that of the version before, marked stale. The filters are
    // still tested on the data as it is now; the facets they do not name are counted over the
    // index's values, and features the write added are not counted until the warm-up ends.
    // Without it each facet ran its own query over every kept feature, 10 to 40 times slower.
    let mut index_stale = false;
    let index = version
        .and_then(|v| crate::facet_index::of(entry, view, v, &collection.id))
        .or_else(|| {
            let now = stale_for?;
            let (index, stale) = crate::facet_index::of(entry, view, now, &collection.id)
                .map(|i| (i, false))
                .or_else(|| {
                    crate::facet_index::before(entry, view, now, &collection.id)
                        .map(|(_, i)| (i, true))
                })?;
            index.covers(collection).then(|| {
                index_stale = stale;
                index
            })
        });
    // Whether the index was made since, by the warm-up or for another request: a failure without
    // it then says nothing about the next request (#2193). Asked with the lock held of what a
    // failure is kept in, which [`TileCaches::forget_failures`] takes after the index is kept.
    let indexed_since = || {
        index.is_none()
            && version.is_some_and(|v| crate::facet_index::has(entry, view, v, &collection.id))
    };
    let read_up_to = if index.is_some() {
        KEPT_INDEXED
    } else {
        named_up_to
    };
    // A window's features found from their boxes in the index (#483): its query took 0.2 to
    // 0.4 s a collection on RINF's Norway, a geometry test per way. The other filters (a
    // graph, the facets') are then tested on those features only.
    let located: Option<Located> = match (&index, located_met) {
        (Some(index), Some((i, met, part))) if Arc::ptr_eq(&i, index) => Some((Some(met), part)),
        (Some(index), _) => located_in(index, &scope, deadline)?,
        _ => None,
    };
    // A text filter's features, found once for the data as it is and shared by the
    // collections, tiles and lists that ask (#935), tested in the index with the other
    // filters: its query per collection searched the text index again each time. Over the
    // features with a geometry, or those the box meets.
    let shared_search: Option<Arc<matches::Matches>> =
        match (&index, all.search.as_ref(), version.or(stale_for)) {
            (Some(index), Some(search), Some(v)) if index.has_boxes() && all.answered_by(index) => {
                matches::shared(entry, view, v, search, timeout)?
            }
            _ => None,
        };
    let searched_base: Option<Vec<u32>> = match (&index, &shared_search, &located) {
        (Some(_), Some(_), Some((Some(met), _))) => Some(met.clone()),
        (Some(index), Some(_), None) => Some(index.located_positions()),
        _ => None,
    };
    let searched_kept: Option<Vec<u32>> = match (&index, &shared_search, &searched_base) {
        (Some(index), Some(found), Some(base)) => kept_in_index(index, base, Some(found), &all),
        _ => None,
    };
    // Facet filters (and graphs) the index holds the values of, without a text search
    // (#1544): tested there too, over the box's features or every feature with a geometry, as
    // a tile tests them. Their queries each tested the box's geometry on every feature again,
    // with a facet's paths: a country's filtered facets of RINF's 31 collections took minutes
    // and gigabytes, and a few such requests at once took the server's memory. Not on a stale
    // index: the filters are tested on the data as it is now.
    let tested_base: Option<Vec<u32>> = match (&index, &located) {
        _ if index_stale
            || all.sparql.is_empty()
            || all.search.is_some()
            || shared_search.is_some() =>
        {
            None
        }
        (Some(index), _) if !index.has_boxes() || !all.answered_by(index) => None,
        (Some(_), Some((Some(met), _))) => Some(met.clone()),
        (Some(index), None) => Some(index.located_positions()),
        _ => None,
    };
    let tested_kept: Option<Vec<u32>> = match (&index, &tested_base) {
        (Some(index), Some(base)) => kept_in_index(index, base, None, &all),
        _ => None,
    };
    let windowed: Option<Vec<u32>> = match (&index, located) {
        _ if searched_kept.is_some() => searched_kept,
        _ if tested_kept.is_some() => tested_kept,
        (Some(index), Some((met, part))) => match met {
            Some(met) if all.sparql.len() == part.len() => Some(met),
            Some(met) if met.is_empty() => Some(met),
            Some(met) if met.len() <= KEPT_INDEXED_WINDOW => {
                let names: Vec<String> = met.iter().map(|&i| index.name(i)).collect();
                let rows = run(
                    entry,
                    &format!(
                        "SELECT DISTINCT ?f WHERE {{ VALUES ?f {{ {} }} {members}{} }}",
                        names.join(" "),
                        all.sparql.replacen(part.as_str(), "", 1)
                    ),
                    capped(timeout, all.computed),
                    view,
                )?;
                let kept: Vec<&str> = rows
                    .iter()
                    .filter_map(|r| match r.first() {
                        Some(Some(Term::NamedNode(n))) => Some(n.as_str()),
                        _ => None,
                    })
                    .collect();
                Some(index.positions(kept))
            }
            _ => None,
        },
        _ => None,
    };
    let all_kept: Option<Vec<String>> = if all.sparql.is_empty() {
        None
    } else if let (Some(index), Some(windowed)) = (&index, &windowed) {
        Some(windowed.iter().map(|&i| index.name(i)).collect())
    } else {
        let rows = run(
            entry,
            &format!(
                "SELECT DISTINCT ?f WHERE {{ {members}{}{drawn} }} LIMIT {}",
                all.sparql,
                read_up_to + 1
            ),
            capped(timeout, all.computed),
            view,
        )?;
        (rows.len() <= read_up_to)
            .then(|| {
                rows.iter()
                    .map(|r| match r.first() {
                        Some(Some(Term::NamedNode(n))) => Some(format!("<{}>", n.as_str())),
                        _ => None,
                    })
                    .collect()
            })
            .flatten()
    };
    let positions: Option<Vec<u32>> = windowed
        .or_else(|| {
            index
                .as_ref()
                .zip(all_kept.as_ref())
                .map(|(index, kept)| index.positions(kept.iter().map(String::as_str)))
        })
        .or_else(|| {
            // No filter, with a colour or bins (#880): every feature with a geometry, counted in
            // the index. Without them the counts are kept for the data version anyway, but a
            // computed facet's query can take longer than it may, and its index has the
            // values (#2193).
            let computed = !index_stale && collection.facets.iter().any(|f| f.select.is_some());
            index
                .as_ref()
                .filter(|index| {
                    all.sparql.is_empty()
                        && (all.color_key.is_some() || bins.is_some() || computed)
                        && index.has_boxes()
                        && (computed || index.covers(collection))
                })
                .map(|index| index.located_positions())
        });
    // For `measure=` (#591): the features the filters keep, in the index they were found in.
    if let (Some(index), Some(positions)) = (&index, &positions) {
        *used = Some(Kept {
            index: Arc::clone(index),
            all: positions.clone(),
            others: Mutex::default(),
        });
    }
    let features = match &all_kept {
        _ if all.sparql.is_empty() => drawable,
        Some(kept) => kept.len() as u64,
        None => count(&all, &drawn)?,
    };
    let kept: Option<Vec<String>> = all_kept.filter(|k| k.len() <= named_up_to);
    // The features without a geometry under the same filters (#445): the map draws none of
    // them, but a list shows them. A filter on the geometry keeps none, and says so with null.
    // Under other filters, one more count, on its own thread beside the facets' queries.
    let mut unlocated = if scope.located {
        None
    } else if all.sparql.is_empty() || undrawn_named.as_ref().is_some_and(|n| n.is_empty()) {
        Some(total.saturating_sub(drawable))
    } else {
        None
    };
    // With a shared text search (#935), those of the features without a geometry it found,
    // tested on the other filters without searching again.
    let searched_undrawn: Option<Vec<String>> = match (&shared_search, &undrawn_named) {
        (Some(found), Some(named)) if unlocated.is_none() && !scope.located => Some(
            named
                .iter()
                .filter(|n| found.contains(n.trim_start_matches('<').trim_end_matches('>')))
                .cloned()
                .collect(),
        ),
        _ => None,
    };
    if searched_undrawn.as_ref().is_some_and(Vec::is_empty) {
        unlocated = Some(0);
    }
    let unsearched = match (&searched_undrawn, &scope.search) {
        (Some(_), Some((_, part))) => Some(Filter {
            sparql: all.sparql.replacen(part.as_str(), "", 1),
            computed: all.computed,
            ..Filter::default()
        }),
        _ => None,
    };
    let unlocated_apart = (!scope.located && unlocated.is_none()).then(|| {
        match searched_undrawn.as_ref().or(undrawn_named.as_ref()) {
            Some(named) => format!(" VALUES ?f {{ {} }}", named.join(" ")),
            None => format!(
                " FILTER NOT EXISTS {{ {} }}",
                collection.geometry.pattern("?f", "?w")
            ),
        }
    });
    let kept_values = kept
        .as_ref()
        .filter(|k| !k.is_empty())
        .map(|k| format!(" VALUES ?f {{ {} }}", k.join(" ")));
    // Computed facets whose failure is remembered for this data version (`FAILED`): counted
    // again, they fail again at once, so counts with only such failures are kept (#476).
    let remembered = std::sync::atomic::AtomicUsize::new(0);
    // A facet answered without a query: none kept, or counted in the collection's facet index
    // (#483). Most of a box's facets are, and they are then answered on the request's own thread:
    // a thread per facet cost about 1 ms a collection, 33 ms for RINF Atlas's 31 (#490).
    let answered = |facet: &Facet, other: &Filter| -> Option<serde_json::Value> {
        // A facet the filters do not name counts over the kept features.
        let over_kept = other.signature == all.signature && kept.is_some();
        if over_kept
            && kept_values.is_none()
            && all.color_key.as_deref() != Some(facet.key.as_str())
        {
            let mut out = if facet.range {
                json!({ "key": facet.key, "title": facet.title, "range": true,
                        "min": null, "max": null, "count": 0, "withValue": 0 })
            } else {
                json!({ "key": facet.key, "title": facet.title, "values": [], "more": false })
            };
            if facet.range
                && let Some(unit) = &facet.unit
            {
                out["unit"] = unit.clone().into();
            }
            if facet.range
                && let Some(classes) = legend(facet, bins, None, None)
            {
                out["classes"] = classes_json(&classes, Some(&vec![0; classes.len()]));
            }
            if facet.is_year() {
                out["year"] = true.into();
            }
            if let Some(n) = facet.color_by {
                out["colorBy"] = n.into();
            }
            return Some(out);
        }
        // Counted in the collection's facet index (#483), over the features the filters keep,
        // when no filter of its own leaves out others. The facet the map is coloured by too,
        // with its legend (#880): its query over all of RINF's running tracks ran out of
        // memory. A colour is no filter: `other`, made without the facet's own filters, has
        // none in its signature, so its filters are the same when its SPARQL is.
        if (other.signature == all.signature
            || (all.color_key.is_some() && other.sparql == all.sparql))
            && let (Some(index), Some(positions)) = (&index, &positions)
            && let Some(out) = indexed_facet(
                facet,
                index,
                positions,
                bins,
                all.color_key.as_deref() == Some(facet.key.as_str()),
                view,
            )
        {
            return Some(out);
        }
        // A facet with filters of its own under a shared text search (#935): its other
        // filters, the search's among them, tested in the index too.
        if let (Some(index), Some(found), Some(base)) = (&index, &shared_search, &searched_base)
            && other.search.is_some()
            && let Some(kept) = kept_in_index(index, base, Some(found), other)
            && let Some(out) = indexed_facet(
                facet,
                index,
                &kept,
                bins,
                all.color_key.as_deref() == Some(facet.key.as_str()),
                view,
            )
        {
            return Some(out);
        }
        // A facet with filters of its own that the index tests (#1544): its other filters
        // tested there, over the same features.
        if let (Some(index), Some(base)) = (&index, &tested_base)
            && other.search.is_none()
            && let Some(kept) = kept_in_index(index, base, None, other)
            && let Some(out) = indexed_facet(
                facet,
                index,
                &kept,
                bins,
                all.color_key.as_deref() == Some(facet.key.as_str()),
                view,
            )
        {
            if let Some(used) = used.as_ref() {
                lock(&used.others).push((other.signature.clone(), kept));
            }
            return Some(out);
        }
        None
    };
    let one = |facet: &Facet| -> Result<serde_json::Value, HttpError> {
        if facet.text {
            // Searched, not counted: its values are too many to list.
            return Ok(json!({ "key": facet.key, "title": facet.title, "text": true }));
        }
        let other = facet_filter(collection, params, true, left_out(facet, params), &scope)?;
        let timeout = capped(timeout, facet.select.is_some() || other.computed);
        let failed_key = version.filter(|_| facet.select.is_some()).map(|v| {
            (
                entry.id,
                view.fingerprint(),
                v,
                format!("{}\n{}\n{}", collection.id, facet.key, other.sparql),
            )
        });
        if let Some(key) = &failed_key
            && let Some(error) = entry
                .map
                .tiles
                .failed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(key)
        {
            remembered.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Err(HttpError(error.0, error.1.clone()));
        }
        let run = |query: &str| {
            let started = std::time::Instant::now();
            let result = run(entry, query, timeout, view);
            // Only a timeout, run to its end: a memory budget or a request cancelled for
            // another reason may pass next time.
            if let (Err(e), Some(key), Some(limit)) = (&result, &failed_key, timeout)
                && e.1 == crate::TIMED_OUT
                && started.elapsed() >= limit
            {
                let mut failed = entry
                    .map
                    .tiles
                    .failed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if !indexed_since() {
                    // The dataset's older data versions are answered no more.
                    failed.retain(|k, _| k.0 != key.0 || k.2 == key.2);
                    if failed.len() >= FAILED_KEPT {
                        failed.clear();
                    }
                    failed.insert(key.clone(), HttpError(e.0, e.1.clone()));
                    remembered.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
            result
        };
        // A facet the filters do not name counts over the kept features.
        let over_kept = other.signature == all.signature && kept.is_some();
        if let Some(out) = answered(facet, &other) {
            return Ok(out);
        }
        let facet_where = match &kept_values {
            Some(values) if over_kept => facet_last(facet, values, ""),
            _ => facet_last(facet, &other.sparql, &drawn),
        };
        if facet.range {
            // The span of the values, under the other facets' filters; numbers as numbers.
            // `?ttNone` is never bound: the features without a number are not counted.
            let v = if facet.mixed_dates { "STR(?v)" } else { "?v" };
            let query = format!(
                "SELECT (MIN({v}) AS ?min) (MAX({v}) AS ?max) (COUNT(DISTINCT ?f) AS ?n) \
                   (COUNT(DISTINCT IF({IS_NUMBER}, ?f, ?ttNone)) AS ?features) WHERE {{ \
                   {members}{facet_where} FILTER(isLiteral(?v)) }}",
            );
            let rows = run(&query)?;
            let row = rows.first();
            let counted = |i: usize| row.map_or(0, |r| number(&r[i]));
            let numbers = counted(3) > 0;
            // Beside numbers, or without them beside dates, other literals are no values (#2582).
            // Literals are in order by kind, so when the first and the last are values, they are
            // the bounds; else those of the values alone are asked for.
            let is_value = |t: &Option<Term>| {
                t.as_ref().is_none_or(|t| {
                    if numbers {
                        self::number(t).is_some()
                    } else {
                        is_date(t)
                    }
                })
            };
            let mut bounds = row.map_or(Vec::new(), |r| r[..2].to_vec());
            if facet.mixed_dates || !bounds.iter().all(is_value) {
                let (v, filter) = if numbers {
                    ("?v", IS_NUMBER)
                } else {
                    (v, IS_DATE)
                };
                bounds = run(&format!(
                    "SELECT (MIN({v}) AS ?min) (MAX({v}) AS ?max) WHERE {{ \
                       {members}{facet_where} FILTER({filter}) }}",
                ))?
                .into_iter()
                .next()
                .unwrap_or_default();
            }
            let bound = |i: usize| match bounds.get(i) {
                Some(Some(t @ Term::Literal(l))) => match self::number(t) {
                    Some(n) => bound_json(n),
                    // A year is a number too.
                    None => match l.value().parse::<f64>() {
                        Ok(n) if n.is_finite() => json!(n),
                        _ => json!(l.value()),
                    },
                },
                _ => serde_json::Value::Null,
            };
            let mut out = json!({
                "key": facet.key,
                "title": facet.title,
                "range": true,
                "min": bound(0),
                "max": bound(1),
                "count": counted(2),
                "withValue": counted(3),
            });
            if let Some(unit) = &facet.unit {
                out["unit"] = unit.clone().into();
            }
            if facet.is_year() {
                out["year"] = true.into();
            }
            if let Some(n) = facet.color_by {
                out["colorBy"] = n.into();
            }
            if all.color_key.as_deref() == Some(facet.key.as_str()) {
                // The map is coloured by it: its legend, with the features drawn in each class.
                let (min, max) = (out["min"].as_f64(), out["max"].as_f64());
                let classes = color_classes(&facet.classes, min, max);
                // Each feature in the class of its highest number, as its tiles colour it.
                let query = format!(
                    "SELECT {} WHERE {{ {{ SELECT ?f (MAX(?v) AS ?m) WHERE {{ \
                       {members}{} FILTER({IS_NUMBER}) }} GROUP BY ?f }} }}",
                    class_sums(&classes),
                    facet_last(facet, &all.sparql, &drawn),
                );
                let rows = run(&query)?;
                let counts: Vec<u64> = (0..classes.len())
                    .map(|i| rows.first().map_or(0, |r| number(&r[i])))
                    .collect();
                out["classes"] = classes
                    .iter()
                    .zip(counts)
                    .map(|((up_to, label), n)| json!({ "upTo": up_to, "label": label, "count": n }))
                    .collect();
            } else if let Some(classes) =
                legend(facet, bins, out["min"].as_f64(), out["max"].as_f64())
            {
                // The features in each class under the other facets' filters, as `min`, `max`
                // and `features` are counted (#590), each by its highest number.
                let counts: Vec<u64> = if out["withValue"].as_u64() == Some(0) {
                    vec![0; classes.len()]
                } else {
                    let query = format!(
                        "SELECT {} WHERE {{ {{ SELECT ?f (MAX(?v) AS ?m) WHERE {{ \
                           {members}{facet_where} FILTER({IS_NUMBER}) }} GROUP BY ?f }} }}",
                        class_sums(&classes),
                    );
                    let rows = run(&query)?;
                    (0..classes.len())
                        .map(|i| rows.first().map_or(0, |r| number(&r[i])))
                        .collect()
                };
                out["classes"] = classes_json(&classes, Some(&counts));
            }
            return Ok(out);
        }
        // Ties at the cut are kept in the store's order: a second sort key costs a second on
        // RINF's 130,000 track ids.
        let read = |limit: usize| -> Result<Vec<(Option<Term>, u64)>, HttpError> {
            let query = format!(
                "SELECT ?v ?n WHERE {{ \
                   {{ SELECT ?v (COUNT(DISTINCT ?f) AS ?n) WHERE {{ {members}{facet_where} }} \
                     GROUP BY ?v ORDER BY DESC(?n) LIMIT {limit} }} }} ORDER BY DESC(?n) STR(?v)",
            );
            Ok(run(&query)?
                .into_iter()
                .map(|mut r| {
                    let n = number(&r[1]);
                    (r.swap_remove(0), n)
                })
                .collect())
        };
        let mut counted = read(FACET_VALUES + 1)?;
        let numeric = |c: &[(Option<Term>, u64)]| {
            c.iter()
                .any(|(v, _)| v.as_ref().and_then(crate::numbers::plain_term).is_some())
        };
        // Numbers are listed by their value (#1751): another way to write one may lie beyond
        // the cut.
        if numeric(&counted) {
            if counted.len() > FACET_VALUES {
                counted = read(MERGED_VALUES)?;
            }
            let merged = crate::numbers::merged(counted);
            counted = merged.counted;
            if !merged.several.is_empty() {
                let rows = run(&format!(
                    "SELECT ?same (COUNT(DISTINCT ?f) AS ?n) WHERE {{ {} {members}{facet_where} }} \
                     GROUP BY ?same",
                    crate::numbers::same_values(&merged.several, "?v"),
                ))?;
                for r in &rows {
                    if let Some(c) = counted.get_mut(number(&r[0]) as usize) {
                        c.1 = number(&r[1]);
                    }
                }
                let text = |v: &Option<Term>| {
                    v.as_ref()
                        .and_then(|v| Some(crate::numbers::value_text(v)?.into_owned()))
                };
                counted.sort_by_cached_key(|(v, n)| (std::cmp::Reverse(*n), text(v)));
            }
        }
        Ok(values_out(facet, &counted))
    };
    // A query per facet, on as many threads as tiles use: a collection of RINF's running
    // tracks has over 40 facets.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut slots: Vec<Mutex<Option<Result<serde_json::Value, HttpError>>>> =
        collection.facets.iter().map(|_| Mutex::new(None)).collect();
    let mut pending = Vec::with_capacity(slots.len());
    for (i, facet) in collection.facets.iter().enumerate() {
        let quick = if facet.text {
            None
        } else {
            match facet_filter(collection, params, true, left_out(facet, params), &scope) {
                Err(e) => Some(Err(e)),
                // A computed facet's remembered failure is answered by `one`.
                Ok(other)
                    if facet.select.is_some()
                        && version.is_some_and(|v| {
                            entry
                                .map
                                .tiles
                                .failed
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .contains_key(&(
                                    entry.id,
                                    view.fingerprint(),
                                    v,
                                    format!("{}\n{}\n{}", collection.id, facet.key, other.sparql),
                                ))
                        }) =>
                {
                    None
                }
                Ok(other) => answered(facet, &other).map(Ok),
            }
        };
        match quick {
            Some(result) => *slots[i].get_mut().unwrap_or_else(|e| e.into_inner()) = Some(result),
            None => pending.push(i),
        }
    }
    let workers = pending.len().min(PARALLEL);
    let apart = std::thread::scope(|scope| {
        let apart = unlocated_apart
            .as_deref()
            .map(|undrawn| scope.spawn(|| count(unsearched.as_ref().unwrap_or(&all), undrawn)));
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((i, facet)) = pending
                        .get(at)
                        .and_then(|&i| collection.facets.get(i).map(|f| (i, f)))
                    else {
                        break;
                    };
                    let result = match one(facet) {
                        // A computed facet that fails (a pattern too slow for the data) leaves
                        // the others: it comes without values, and says why.
                        Err(e) if facet.select.is_some() => Ok(json!({
                            "key": facet.key,
                            "title": facet.title,
                            "values": [],
                            "more": false,
                            "error": e.1,
                        })),
                        result => result,
                    };
                    let failed = result.is_err();
                    *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                    if failed {
                        // The others stop at their next facet.
                        next.store(pending.len(), std::sync::atomic::Ordering::Relaxed);
                        break;
                    }
                }
            });
        }
        apart.map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
    });
    if let Some(n) = apart {
        unlocated = Some(n?);
    }
    let mut facets = Vec::with_capacity(slots.len());
    for slot in slots {
        // Empty only after another facet failed, which then returns its error.
        if let Some(result) = slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
            facets.push(result?);
        }
    }
    // The same features as a SPARQL query, to open in the query page: each once, with one
    // of its geometries, so MatGUI can map them and the limit counts features.
    let query = format!(
        "SELECT ?f (SAMPLE(?g) AS ?geometry) WHERE {{\n  {members}\n  {}\n {}\n}}\nGROUP BY ?f\nLIMIT 1000\n",
        collection.geometry.pattern("?f", "?g"),
        all.sparql,
    );
    let mut counts = json!({ "collection": collection.id, "features": features, "unlocated": unlocated, "facets": facets, "query": query });
    if index_stale {
        counts["stale"] = true.into();
    }
    // Kept when every facet was counted, or failed for good on this data version: a computed
    // facet that failed for another reason (a memory budget, the request's own deadline) may
    // pass next time. Not kept, a collection with a facet that fails for good would be
    // counted again at each request, or answered stale until the next write (#476).
    let failures = counts["facets"]
        .as_array()
        .map_or(0, |f| f.iter().filter(|f| f.get("error").is_some()).count());
    let counted = failures <= remembered.load(std::sync::atomic::Ordering::Relaxed);
    // Nothing of a request that was stopped is kept (#878): its queries failed with its end.
    view.check()?;
    // Nor a failure from before the index was made (#2193), asked with each lock held below.
    let outdated = || failures > 0 && indexed_since();
    // A graph's counts only as the warm-up makes them, one graph at a time: those of any other
    // graphs a request names would fill the map, and its clearing drop the warmed ones.
    if let Some(key) = unfiltered.filter(|_| warming || scope.signature.is_empty())
        && counted
        && !index_stale
    {
        let mut kept = entry
            .map
            .tiles
            .unfiltered
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // The dataset's older data versions are answered no more.
        kept.retain(|k, _| k.0 != key.0 || k.2 == key.2);
        if kept.len() >= UNFILTERED_KEPT {
            kept.clear();
        }
        let (dataset, fingerprint, version, id) = key.clone();
        if !outdated() {
            kept.insert(key, counts.clone());
        }
        drop(kept);
        let mut previous = entry
            .map
            .tiles
            .previous
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if previous.len() >= UNFILTERED_KEPT {
            previous.clear();
        }
        let newer = previous
            .get(&(dataset, fingerprint, id.clone()))
            .is_some_and(|(v, _)| v.1 == version.1 && v.0 > version.0);
        if !newer && !outdated() {
            previous.insert((dataset, fingerprint, id), (version, counts.clone()));
        }
    }
    Ok(counts)
}

/// The values a facet query reads to put the numbers written in several ways together.
const MERGED_VALUES: usize = 10_000;

/// A facet's pattern after the filters of the others and the check that a feature is drawn,
/// in the order a facet query joins them, so that the facet's value (a computed facet's
/// `BIND` above all) is read only for the features they keep, not for every feature of the
/// class (#256: an ERTMS check over all 40,000 running tracks for the 1,258 of one country
/// above a speed). A computed facet's variables are its own (renamed by `inline_select`), and
/// `drawn` names only `?f`, so the order changes no answer.
/// A values facet's answer from its most frequent values and their counts, the first
/// [`FACET_VALUES`] of them and `more` when there are others.
fn values_out(facet: &Facet, counted: &[(Option<Term>, u64)]) -> serde_json::Value {
    use serde_json::json;
    use std::borrow::Cow;
    use std::collections::hash_map::Entry as Slot;
    // By their text, as filters and tiles compare them: `160` and `"160"` are one value, with
    // their counts added up. The map's colours need each text once (#1727).
    let mut texts: Vec<(Cow<'_, str>, u64)> = Vec::with_capacity(counted.len().min(FACET_VALUES));
    let mut at: HashMap<Cow<'_, str>, usize> = HashMap::new();
    for (v, n) in counted.iter().take(FACET_VALUES) {
        let Some(text) = v.as_ref().and_then(crate::numbers::value_text) else {
            continue;
        };
        match at.entry(text) {
            Slot::Occupied(e) => texts[*e.get()].1 += n,
            Slot::Vacant(e) => {
                texts.push((e.key().clone(), *n));
                e.insert(texts.len() - 1);
            }
        }
    }
    // Stable: values of one count stay in the order they came.
    texts.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    let values: Vec<serde_json::Value> = texts
        .into_iter()
        // Labelled for the reader's language by `label_values` (#260).
        .map(|(value, n)| json!({ "value": value, "label": null, "count": n }))
        .collect();
    let mut out = json!({
        "key": facet.key,
        "title": facet.title,
        "values": values,
        "more": counted.len() > FACET_VALUES,
    });
    // So that a map can say "yes" and "no", and leave the text "true" as it is (#1636).
    let boolean = |v: &Option<Term>| match v {
        Some(Term::Literal(l)) => l.datatype() == oxigraph::model::vocab::xsd::BOOLEAN,
        _ => false,
    };
    if !counted.is_empty() && counted.iter().all(|(v, _)| boolean(v)) {
        out["boolean"] = true.into();
    }
    if let Some(n) = facet.color_by {
        out["colorBy"] = n.into();
    }
    out
}

fn facet_last(facet: &Facet, filters: &str, drawn: &str) -> String {
    format!("{filters}{drawn}{}", facet.bind("?f", "?v"))
}

/// Collections one request for facets takes at most.
const MAX_FACET_COLLECTIONS: usize = 64;

/// The facets of several collections, as `/{ds}/tiles/facets?collection=…` answers them:
/// `collections`, each one's own answer; `features`, their sum; and `shared`, the facets whose
/// key more than one of them has, summed over those: a value's counts added up (the 50 most
/// frequent kept, `more` when any collection had more: then the sums are lower bounds, as each
/// collection lists only its own 50 most frequent values), a range's lowest `min`, highest
/// `max` and its counts added up (when all its bounds are numbers, or all text such as dates,
/// and it has one unit). A feature of two of the classes is counted in each.
/// Whether `e` is a query past its query memory (a 503), or a full-text search whose matches
/// are (a 400): what more query memory would answer.
fn out_of_memory(e: &HttpError) -> bool {
    (e.0 == 503 && e.1.contains("more memory than its limit"))
        || (e.0 == 400 && e.1.starts_with("full-text search:") && e.1.contains("query memory"))
}

/// The answer for a collection of a facets request whose facets could not be counted within
/// the query memory (#994): no counts, and why.
fn uncounted(collection: &Collection, e: &HttpError) -> serde_json::Value {
    serde_json::json!({
        "collection": collection.id,
        "title": collection.title,
        "features": null,
        "unlocated": null,
        "facets": [],
        "counted": false,
        "error": e.1,
    })
}

/// The `combinations` of one facet of several collections, added up by their text into `out`
/// (#2369): null when one of them has none counted. As for the values, a count is a lower bound
/// where a collection has more than it lists.
fn share_combinations(
    out: &mut serde_json::Value,
    facets: &[(&str, &serde_json::Value)],
    lengths: bool,
) {
    use serde_json::{Value, json};
    let Some(lists) = facets
        .iter()
        .map(|(_, f)| f["combinations"].as_array())
        .collect::<Option<Vec<_>>>()
    else {
        out["combinations"] = Value::Null;
        return;
    };
    let mut by_text: HashMap<&str, (u64, Option<f64>, &Value)> = HashMap::new();
    for c in lists.into_iter().flatten() {
        let (n, km) = (c["count"].as_u64().unwrap_or(0), c["km"].as_f64());
        by_text
            .entry(c["value"].as_str().unwrap_or_default())
            .and_modify(|at| {
                at.0 += n;
                at.1 = at.1.zip(km).map(|(a, b)| a + b);
            })
            .or_insert((n, km, &c["values"]));
    }
    let mut found: Vec<_> = by_text.into_iter().collect();
    found.sort_unstable_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(b.0)));
    out["moreCombinations"] = (found.len() > FACET_VALUES
        || facets.iter().any(|(_, f)| f["moreCombinations"] == true))
    .into();
    out["combinations"] = found
        .into_iter()
        .take(FACET_VALUES)
        .map(|(text, (n, km, values))| {
            let mut c = json!({ "value": text, "values": values, "count": n });
            if lengths {
                c["km"] = km.map(|k| (k * 1000.0).round() / 1000.0).into();
            }
            c
        })
        .collect();
}

fn combine_facets(each: Vec<serde_json::Value>) -> serde_json::Value {
    use serde_json::{Value, json};
    let total: u64 = each.iter().filter_map(|c| c["features"].as_u64()).sum();
    // Null when a filter on the geometry left them out of every collection.
    let unlocated: Option<u64> = each
        .iter()
        .filter_map(|c| c["unlocated"].as_u64())
        .reduce(|a, b| a + b);
    // Facets by key, in the order they first come.
    let mut keys: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, Vec<(&str, &Value)>> = HashMap::new();
    for c in &each {
        let collection = c["collection"].as_str().unwrap_or_default();
        for f in c["facets"].as_array().into_iter().flatten() {
            let Some(key) = f["key"].as_str() else {
                continue;
            };
            if !by_key.contains_key(key) {
                keys.push(key.to_owned());
            }
            by_key
                .entry(key.to_owned())
                .or_default()
                .push((collection, f));
        }
    }
    let mut shared = Vec::new();
    for key in keys {
        let facets = &by_key[&key];
        if facets.len() < 2 {
            continue;
        }
        let first = facets[0].1;
        let mut out = json!({
            "key": key,
            "title": first["title"],
            "collections": facets.iter().map(|(c, _)| *c).collect::<Vec<_>>(),
        });
        if facets.iter().any(|(_, f)| f["error"].is_string()) {
            out["error"] = facets
                .iter()
                .find_map(|(_, f)| f["error"].as_str())
                .unwrap_or_default()
                .into();
        }
        if facets.iter().all(|(_, f)| f["text"] == true) {
            out["text"] = true.into();
        } else if facets.iter().all(|(_, f)| f["range"] == true) {
            // One unit, or none: a span over metres and kilometres means nothing.
            let mut units: Vec<&Value> = facets.iter().map(|(_, f)| &f["unit"]).collect();
            units.dedup();
            if units.len() > 1 {
                continue;
            }
            // Bounds are numbers, infinity too, or the text of dates and times (ISO: in order as text);
            // a collection without values has none. Of both kinds: not shared.
            let bounds: Vec<&Value> = facets
                .iter()
                .flat_map(|(_, f)| [&f["min"], &f["max"]])
                .filter(|v| !v.is_null())
                .collect();
            let (min, max) = if bounds.iter().all(|v| bound_number(v).is_some()) {
                let numbers = |key: &'static str| {
                    facets
                        .iter()
                        .filter_map(move |(_, f)| bound_number(&f[key]))
                };
                (
                    numbers("min").reduce(f64::min).map(bound_json),
                    numbers("max").reduce(f64::max).map(bound_json),
                )
            } else if bounds
                .iter()
                .all(|v| v.is_string() && bound_number(v).is_none())
            {
                let texts =
                    |key: &'static str| facets.iter().filter_map(move |(_, f)| f[key].as_str());
                (
                    texts("min").min().map(Value::from),
                    texts("max").max().map(Value::from),
                )
            } else {
                continue;
            };
            out["range"] = true.into();
            out["min"] = min.unwrap_or(Value::Null);
            out["max"] = max.unwrap_or(Value::Null);
            out["count"] = facets
                .iter()
                .filter_map(|(_, f)| f["count"].as_u64())
                .sum::<u64>()
                .into();
            // The features with a number, summed as `count` is (#590). The classes' counts are
            // not: the collections need not have the same classes.
            out["withValue"] = facets
                .iter()
                .filter_map(|(_, f)| f["withValue"].as_u64())
                .sum::<u64>()
                .into();
            if let Some(unit) = units.first().and_then(|u| u.as_str()) {
                out["unit"] = unit.into();
            }
        } else if facets.iter().all(|(_, f)| f["values"].is_array()) {
            // With `measure=length` (#591), each value's kilometres summed too: null when a
            // collection has none.
            let measured = facets.iter().any(|(_, f)| {
                f["values"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|v| v.get("km").is_some())
            });
            let mut values: Vec<(String, Value, u64, Option<f64>)> = Vec::new();
            for (_, f) in facets {
                for v in f["values"].as_array().into_iter().flatten() {
                    let value = v["value"].as_str().unwrap_or_default().to_owned();
                    let n = v["count"].as_u64().unwrap_or(0);
                    let km = v["km"].as_f64();
                    match values.iter_mut().find(|(x, _, _, _)| *x == value) {
                        Some(found) => {
                            found.2 += n;
                            found.3 = found.3.zip(km).map(|(a, b)| a + b);
                            if found.1.is_null() {
                                found.1 = v["label"].clone();
                            }
                        }
                        None => values.push((value, v["label"].clone(), n, km)),
                    }
                }
            }
            values.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
            let more = values.len() > FACET_VALUES || facets.iter().any(|(_, f)| f["more"] == true);
            values.truncate(FACET_VALUES);
            out["values"] = values
                .into_iter()
                .map(|(value, label, count, km)| {
                    let mut v = json!({ "value": value, "label": label, "count": count });
                    if measured {
                        v["km"] = km.map(|k| (k * 1000.0).round() / 1000.0).into();
                    }
                    v
                })
                .collect();
            out["more"] = more.into();
            if facets.iter().any(|(_, f)| f.get("combinations").is_some()) {
                share_combinations(&mut out, facets, measured);
            }
        } else {
            // Of different kinds in different collections: not summed.
            continue;
        }
        // The features without a value (#591), summed when each collection counted them.
        if facets.iter().all(|(_, f)| f["missing"].is_object()) {
            out["missing"] = json!({
                "count": facets
                    .iter()
                    .filter_map(|(_, f)| f["missing"]["count"].as_u64())
                    .sum::<u64>(),
            });
            if facets.iter().any(|(_, f)| f["missing"].get("km").is_some()) {
                out["missing"]["km"] = sum_km(facets.iter().map(|(_, f)| &f["missing"]["km"]));
            }
        }
        shared.push(out);
    }
    let mut out =
        json!({ "collections": each, "features": total, "unlocated": unlocated, "shared": shared });
    if each.iter().any(|c| c.get("km").is_some()) {
        out["km"] = sum_km(each.iter().map(|c| &c["km"]));
    }
    // The collections not counted within the query memory (#994): `features` leaves them out.
    let uncounted: Vec<&Value> = each
        .iter()
        .filter(|c| c["counted"] == false)
        .map(|c| &c["collection"])
        .collect();
    if !uncounted.is_empty() {
        out["uncounted"] = json!(uncounted);
    }
    out
}

/// The sum of kilometres, to the metre; null when one is not a number (#591).
fn sum_km<'a>(each: impl Iterator<Item = &'a serde_json::Value>) -> serde_json::Value {
    let mut sum = 0.0;
    for km in each {
        match km.as_f64() {
            Some(k) => sum += k,
            None => return serde_json::Value::Null,
        }
    }
    serde_json::json!((sum * 1000.0).round() / 1000.0)
}

/// The longest a computed facet's values are counted: on a large dataset its pattern can run
/// far longer than a plain path, and the map waits for every facet.
const COMPUTED_TIMEOUT: Duration = Duration::from_secs(10);
/// `timeout`, or at most [`COMPUTED_TIMEOUT`] for a query that reads a computed facet.
fn capped(timeout: Option<Duration>, computed: bool) -> Option<Duration> {
    if computed {
        Some(timeout.map_or(COMPUTED_TIMEOUT, |t| t.min(COMPUTED_TIMEOUT)))
    } else {
        timeout
    }
}

/// Collections' unfiltered facet counts kept, at most (#258).
const UNFILTERED_KEPT: usize = 4096;
/// Dataset, grants' fingerprint, data version and collection.
type UnfilteredKey = (u64, Option<u64>, crate::ogc::DataVersion, String);
/// Dataset, grants' fingerprint and collection.
type PreviousKey = (u64, Option<u64>, String);

/// Whether the data version `v` is one before `than`: an older store generation, or the same
/// with other shapes. A newer generation, written while a warm-up ran, is not.
pub(crate) fn older(v: crate::ogc::DataVersion, than: crate::ogc::DataVersion) -> bool {
    v != than && v.0 <= than.0
}

/// Failures of computed facets kept, at most.
const FAILED_KEPT: usize = 1024;
/// Dataset, grants' fingerprint, data version, and collection, facet and the other facets'
/// filter.
type FailedKey = (u64, Option<u64>, crate::ogc::DataVersion, String);

/// Zoom past which a map overzooms the tiles of the deepest zoom it fetches (#595): 4096 units
/// over a tile at zoom 16 are 15 cm or less, half a pixel when the map shows zoom 18. Tiles from
/// zoom 14 are not simplified, so zoom 17 and 18 tiles drew the same shapes on a finer grid,
/// and each was a level of uncached requests more while a user zoomed in.
const STYLE_MAX_ZOOM: u32 = 16;

/// A MapLibre style (version 8) of the dataset's map: its tiles as one vector source, and for
/// each collection a fill, a line and a circle layer (`{id}-fill`, `{id}-line`, `{id}-point`)
/// in the collection's colour, from its `tts:minZoom`, over the server's base map if it has
/// one. `metadata."tripletrail:collections"` lists the collections for a legend.
fn style(
    dataset: &str,
    collections: &[Collection],
    base: &str,
    basemap: Option<(&str, &str)>,
    tile_version: Option<&str>,
) -> serde_json::Value {
    use serde_json::json;
    let mut sources = serde_json::Map::new();
    let mut layers = Vec::new();
    match basemap {
        Some((tiles, attribution)) => {
            sources.insert(
                "basemap".into(),
                json!({
                    "type": "raster",
                    "tiles": [tiles],
                    "tileSize": 256,
                    "maxzoom": 19,
                    "attribution": attribution,
                }),
            );
            layers.push(json!({ "id": "basemap", "type": "raster", "source": "basemap" }));
        }
        None => layers.push(json!({
            "id": "background",
            "type": "background",
            "paint": { "background-color": "#f4f4f1" },
        })),
    }
    sources.insert(
        "tripletrail".into(),
        json!({
            "type": "vector",
            "tiles": [match tile_version {
                Some(v) => format!("{base}/all/{{z}}/{{x}}/{{y}}.mvt?{TILE_VERSION_KEY}={v}"),
                None => format!("{base}/all/{{z}}/{{x}}/{{y}}.mvt"),
            }],
            "minzoom": 0,
            "maxzoom": STYLE_MAX_ZOOM,
        }),
    );
    let of = |types: &[&str]| json!(["in", ["geometry-type"], ["literal", types]]);
    let mut legend = Vec::new();
    // The colours of collections without a `tts:color`, in turn.
    let mut spare = PALETTE.iter().cycle();
    // Areas below lines below points, so nothing hides what is smaller; within each, by
    // `tts:drawOrder` (higher on top), else the collections with more features first, below
    // the sparser ones.
    let mut order: Vec<&Collection> = collections.iter().collect();
    order.sort_by_key(|c| {
        (
            c.draw_order.unwrap_or(0),
            std::cmp::Reverse(c.instances.unwrap_or(0)),
        )
    });
    let mut fills = Vec::new();
    let mut lines = Vec::new();
    let mut points = Vec::new();
    for c in collections {
        let color = c
            .color
            .clone()
            .unwrap_or_else(|| (*spare.next().unwrap_or(&PALETTE[0])).to_owned());
        let min = c.min_zoom.unwrap_or(0);
        let layer = |kind: &str, ty: &str, filter: serde_json::Value, paint: serde_json::Value| {
            json!({
                "id": format!("{}-{kind}", c.id),
                "type": ty,
                "source": "tripletrail",
                "source-layer": c.id,
                "minzoom": min,
                "filter": filter,
                "paint": paint,
                // From this zoom a tile sends every feature of the layer with its IRI, so a
                // click finds each one (#597); below it small features share their pixel.
                "metadata": { "tripletrail:collection": c.id, "tripletrail:completeFrom": min.max(merge_below(c)) },
            })
        };
        fills.push(layer(
            "fill",
            "fill",
            of(&["Polygon", "MultiPolygon"]),
            json!({ "fill-color": color, "fill-opacity": 0.25 }),
        ));
        lines.push(layer(
            "line",
            "line",
            of(&["LineString", "MultiLineString", "Polygon", "MultiPolygon"]),
            json!({
                "line-color": color,
                "line-width": ["interpolate", ["linear"], ["zoom"], 4, 1, 14, 3],
            }),
        ));
        points.push(layer(
            "point",
            "circle",
            of(&["Point", "MultiPoint"]),
            json!({
                "circle-color": color,
                "circle-radius": ["interpolate", ["linear"], ["zoom"], 4, 2.5, 14, 6],
                "circle-stroke-color": "#ffffff",
                "circle-stroke-width": 1,
            }),
        ));
        let mut entry = json!({
            "id": c.id,
            "title": c.title,
            "class": c.class.as_str(),
            "color": color,
            "minZoom": min,
        });
        if c.has_time() {
            entry["time"] = true.into();
        }
        if let Some(description) = &c.description {
            entry["description"] = description.clone().into();
        }
        if let Some(n) = c.instances {
            entry["instances"] = n.into();
        }
        legend.push(entry);
    }
    // The legend by the shapes' `sh:order`, then by title; collections whose class the
    // profile did not find (shapes of the dataset's own for classes not in the data) last.
    let unknown =
        |c: &Collection| c.instances.is_none() && collections.iter().any(|o| o.instances.is_some());
    let mut listed: Vec<(&Collection, serde_json::Value)> =
        collections.iter().zip(legend).collect();
    listed.sort_by(|(a, _), (b, _)| {
        (
            unknown(a),
            a.order.unwrap_or(i64::MAX),
            a.title.to_lowercase(),
        )
            .cmp(&(
                unknown(b),
                b.order.unwrap_or(i64::MAX),
                b.title.to_lowercase(),
            ))
    });
    let legend: Vec<serde_json::Value> = listed.into_iter().map(|(_, e)| e).collect();
    let rank: HashMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.as_str(), i))
        .collect();
    for kind in [&mut fills, &mut lines, &mut points] {
        kind.sort_by_key(|l| {
            l["metadata"]["tripletrail:collection"]
                .as_str()
                .and_then(|id| rank.get(id).copied())
                .unwrap_or(0)
        });
    }
    layers.extend(fills);
    layers.extend(lines);
    layers.extend(points);
    let mut metadata = json!({ "tripletrail:collections": legend });
    let views = map_views(collections);
    if !views.is_empty() {
        metadata["tripletrail:views"] = views.into();
    }
    // What the map page takes out of the labels it looks up itself (#260).
    if let Some(strip) = collections.first().and_then(|c| c.label_strip.as_ref()) {
        metadata["tripletrail:labelStrip"] = strip.as_str().into();
    }
    json!({
        "version": 8,
        "name": dataset,
        "metadata": metadata,
        "sources": sources,
        "layers": layers,
    })
}

/// The base maps the Map page lets viewers switch between: the server's own (`--map-tiles`,
/// key `map`) first, then each `--map-basemap` (keys `basemap-1`, `basemap-2`…), each with
/// its `key`, `title`, `tiles` (an XYZ URL template), `attribution` and `maxzoom` (the last
/// zoom of its tiles). The page adds a grey version of the first and a plain background.
pub(crate) fn basemaps(
    tiles: Option<&str>,
    attribution: Option<&str>,
    more: &[crate::Basemap],
) -> serde_json::Value {
    use serde_json::json;
    let mut list = Vec::new();
    if let Some(tiles) = tiles {
        let title = if tiles.contains("tile.openstreetmap.org") {
            "OpenStreetMap"
        } else {
            "Base map"
        };
        list.push(json!({
            "key": "map",
            "title": title,
            "tiles": tiles,
            "attribution": attribution.unwrap_or_default(),
            "maxzoom": crate::Basemap::DEFAULT_MAXZOOM,
        }));
    }
    for (i, b) in more.iter().enumerate() {
        list.push(json!({
            "key": format!("basemap-{}", i + 1),
            "title": b.title,
            "tiles": b.tiles,
            "attribution": b.attribution,
            "maxzoom": b.maxzoom,
        }));
    }
    list.into()
}

/// The map views of the collections (`tts:MapView`), by `sh:order` then title: for each, its
/// `key`, `title`, `description`, the `collections` it shows, and the `filters` (`{id: {key:
/// [values] | {min, max}}}`) and `colors` (`{id: key}`) it sets on them, and the `facets`
/// it lists first (`{id: [key]}`, also of collections it hides). A view shows only the
/// collections the caller sees; one that shows none is left out.
fn map_views(collections: &[Collection]) -> Vec<serde_json::Value> {
    use crate::ogc::ViewChoice;
    use serde_json::json;
    let mut views: Vec<(Option<i64>, String, serde_json::Value)> = Vec::new();
    for c in collections {
        for part in c.views.iter().filter(|p| p.shows) {
            let at = match views
                .iter()
                .position(|(_, _, v)| v["key"] == part.key.as_str())
            {
                Some(at) => at,
                None => {
                    let mut view = json!({
                        "key": part.key,
                        "title": part.title,
                        "collections": [],
                        "filters": {},
                        "colors": {},
                        "facets": {},
                    });
                    if let Some(d) = &part.description {
                        view["description"] = d.clone().into();
                    }
                    views.push((part.order, part.title.to_lowercase(), view));
                    views.len() - 1
                }
            };
            let view = &mut views[at].2;
            if let Some(list) = view["collections"].as_array_mut() {
                list.push(c.id.clone().into());
            }
            let mut filters = serde_json::Map::new();
            for (key, choice) in &part.filters {
                let value = match choice {
                    ViewChoice::Values(values) => json!(values),
                    ViewChoice::Range(min, max) => {
                        json!({ "min": min.clone().unwrap_or_default(), "max": max.clone().unwrap_or_default() })
                    }
                };
                filters.insert(key.clone(), value);
            }
            if !filters.is_empty() {
                view["filters"][c.id.as_str()] = filters.into();
            }
            if let Some(key) = &part.color {
                view["colors"][c.id.as_str()] = key.clone().into();
            }
            if !part.facets.is_empty() {
                view["facets"][c.id.as_str()] = part.facets.clone().into();
            }
        }
    }
    // A layer a view hides lists the view's facets first too, once shown by hand: of the
    // views listed, those that show a collection.
    for c in collections {
        for part in c.views.iter().filter(|p| !p.shows) {
            if let Some((_, _, view)) = views
                .iter_mut()
                .find(|(_, _, v)| v["key"] == part.key.as_str())
            {
                view["facets"][c.id.as_str()] = part.facets.clone().into();
            }
        }
    }
    views.sort_by(|a, b| (a.0.unwrap_or(i64::MAX), &a.1).cmp(&(b.0.unwrap_or(i64::MAX), &b.1)));
    views.into_iter().map(|(_, _, v)| v).collect()
}

/// Whether two boxes meet, their edges included.
fn meets(a: &geo::Rect<f64>, b: &geo::Rect<f64>) -> bool {
    a.min().x <= b.max().x
        && b.min().x <= a.max().x
        && a.min().y <= b.max().y
        && b.min().y <= a.max().y
}

/// [`tile_window`] as a box (CRS84).
fn tile_rect(z: u32, x: u32, y: u32) -> geo::Rect<f64> {
    let grow = f64::from(BUFFER) / f64::from(EXTENT);
    let (minx, miny, maxx, maxy) = bounds(z, x, y, grow);
    let (west, south) = lon_lat(minx, miny);
    let (east, north) = lon_lat(maxx, maxy);
    geo::Rect::new(
        geo::coord! { x: west, y: south },
        geo::coord! { x: east, y: north },
    )
}

/// The Web Mercator bounds of a tile: `(minx, miny, maxx, maxy)`, grown by `grow` of its width.
/// The area tile `z/x/y` draws, with its buffer, as CRS84 WKT.
fn tile_window(z: u32, x: u32, y: u32) -> String {
    let grow = f64::from(BUFFER) / f64::from(EXTENT);
    let (minx, miny, maxx, maxy) = bounds(z, x, y, grow);
    let (west, south) = lon_lat(minx, miny);
    let (east, north) = lon_lat(maxx, maxy);
    format!(
        "POLYGON(({west} {south}, {east} {south}, {east} {north}, {west} {north}, {west} {south}))"
    )
}

fn bounds(z: u32, x: u32, y: u32, grow: f64) -> (f64, f64, f64, f64) {
    let size = 2.0 * HALF / f64::from(1u32 << z.min(31));
    let margin = size * grow;
    let minx = -HALF + f64::from(x) * size;
    let maxy = HALF - f64::from(y) * size;
    (
        minx - margin,
        maxy - size - margin,
        minx + size + margin,
        maxy + margin,
    )
}

/// Longitude and latitude of a Web Mercator point.
fn lon_lat(x: f64, y: f64) -> (f64, f64) {
    let lon = (x / HALF * 180.0).clamp(-180.0, 180.0);
    let lat = (y / HALF * std::f64::consts::PI).sinh().atan().to_degrees();
    (lon, lat)
}

/// How detailed a WKT is: its coordinates, then its length (digits).
pub(crate) fn detail(wkt: &str) -> (usize, usize) {
    (wkt.matches(',').count(), wkt.len())
}

/// A tile's chosen geometry of each feature, with the [`Rank`] of its alternative.
type Chosen = HashMap<NamedNode, (Rank, Term)>;

/// Layer tiles by collection id.
type Layers = Vec<(String, Vec<u8>)>;

/// Most features near a tile that its query names (#557).
const NAMED_IN_TILE: usize = 64;

/// Queries run at once for the layers of one tile.
const PARALLEL: usize = 4;

/// Most features without a geometry that the facet queries leave out by name rather than by
/// testing every feature's geometry path.
const UNDRAWN_NAMED: usize = 1000;

/// Most features kept by a request's filters that its facet queries name, rather than test
/// the filters again (#257).
const KEPT_NAMED: usize = 5000;
/// Most kept features read to count the facets in a collection's [facet
/// index](crate::facet_index) (#483).
const KEPT_INDEXED: usize = 1_000_000;
/// Most features in a window that the other filters are tested on by name (#483).
const KEPT_INDEXED_WINDOW: usize = 50_000;
/// [`KEPT_NAMED`] when the only filter is `graph` (#478).
const KEPT_NAMED_IN_GRAPHS: usize = 50_000;

/// Features near a tile from which its layers drawn from their facet indexes are drawn on
/// several threads (#922): below it, starting them costs more than it saves.
const DRAWN_IN_PARALLEL: usize = 5_000;

/// `draw` of each of `layers`, in their order: on up to [`PARALLEL`] threads of the query
/// pool when they hold at least [`DRAWN_IN_PARALLEL`] features `near` the tile (#922), the
/// largest layers first, else here one after another. `--query-threads 1` keeps them here.
fn drawn_in_parallel<L: Sync, T: Send>(
    layers: &[L],
    near: impl Fn(&L) -> usize,
    draw: impl Fn(&L) -> T + Sync,
) -> Vec<T> {
    let sizes: Vec<usize> = layers.iter().map(near).collect();
    if layers.len() < 2 || sizes.iter().sum::<usize>() < DRAWN_IN_PARALLEL {
        return layers.iter().map(draw).collect();
    }
    let mut order: Vec<usize> = (0..layers.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(sizes[i]));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<T>>> = layers.iter().map(|_| Mutex::new(None)).collect();
    tripletrail::store::par::workers(PARALLEL.min(layers.len()), || {
        loop {
            let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(&i) = order.get(n) else { break };
            let drawn = draw(&layers[i]);
            *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(drawn);
        }
    });
    #[allow(
        clippy::expect_used,
        reason = "the caller's thread takes every layer left"
    )]
    slots
        .into_iter()
        .map(|slot| {
            slot.into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .expect("every layer is drawn")
        })
        .collect()
}

/// The layer tiles of `collections`, by collection id. Collections that read their geometry
/// through the same path share one query (with `VALUES` over their classes), so the spatial
/// index is asked once; those groups run on up to [`PARALLEL`] threads.
#[allow(clippy::too_many_arguments)]
fn make_tiles(
    entry: &Entry,
    collections: &[&Collection],
    filters: &HashMap<String, Filter>,
    candidates: &HashMap<&str, Vec<String>>,
    z: u32,
    x: u32,
    y: u32,
    timeout: Option<Duration>,
    view: &View,
    budget: &Budget,
) -> Result<Layers, HttpError> {
    let mut groups: Vec<Vec<&Collection>> = Vec::new();
    // A filtered collection is read on its own, with its filter.
    for c in collections {
        let shared = !filters.contains_key(c.id.as_str());
        match groups.iter_mut().find(|g| {
            shared && !filters.contains_key(g[0].id.as_str()) && g[0].geometry == c.geometry
        }) {
            Some(group) => group.push(c),
            None => groups.push(vec![c]),
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Mutex<Vec<Result<Layers, HttpError>>> = Mutex::new(Vec::new());
    let workers = groups.len().clamp(1, PARALLEL);
    // The request's query memory, shared by the queries that run at once (#771).
    let view = &view.share(workers);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(group) = groups.get(i) else { break };
                    let own = filters.get(group[0].id.as_str());
                    let filter = own.map_or("", |f| f.sparql.as_str());
                    let color = own.and_then(|f| f.color.as_ref().map(|(p, r)| (p.as_str(), *r)));
                    let props: Vec<(&str, &str, Carries)> = own.map_or_else(Vec::new, |f| {
                        f.props
                            .iter()
                            .map(|(k, p, r)| (k.as_str(), p.as_str(), *r))
                            .collect()
                    });
                    // Filtered or coloured by a computed facet: capped as its counts are.
                    let timeout = capped(timeout, own.is_some_and(|f| f.computed));
                    // The group's features near the tile, when each of its collections has them.
                    let only: Option<Vec<&str>> = group
                        .iter()
                        .map(|c| candidates.get(c.id.as_str()))
                        .collect::<Option<Vec<_>>>()
                        .map(|names| {
                            let mut names: Vec<&str> =
                                names.into_iter().flatten().map(String::as_str).collect();
                            names.sort_unstable();
                            names.dedup();
                            names
                        });
                    let result = group_tiles(
                        entry,
                        group,
                        only.as_deref(),
                        filter,
                        color,
                        &props,
                        z,
                        x,
                        y,
                        timeout,
                        view,
                        budget,
                    );
                    let failed = result.is_err();
                    results
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(result);
                    if failed {
                        // The others stop at their next group.
                        next.store(groups.len(), std::sync::atomic::Ordering::Relaxed);
                        break;
                    }
                }
            });
        }
    });
    let mut out = Vec::new();
    for result in results.into_inner().unwrap_or_else(|e| e.into_inner()) {
        out.extend(result?);
    }
    entry.stats.map_tiles_made.fetch_add(
        u64::try_from(out.len()).unwrap_or(u64::MAX),
        std::sync::atomic::Ordering::Relaxed,
    );
    Ok(out)
}

fn too_many(id: &str, z: u32, x: u32, y: u32) -> HttpError {
    HttpError(
        413,
        format!(
            "More than {MAX_FEATURES} features of {id} in tile {z}/{x}/{y}: zoom in, or give the \
             collection an tts:minZoom in the dataset's shapes"
        ),
    )
}

/// `view` for a request of the map or the OGC API (#771): the queries it runs may hold the
/// dataset's `queryMemory` together, or the server's `--query-memory` when the dataset sets
/// none, or, with neither, as much as the dataset's tile builds may ([`Budget::of`]: 1 GiB,
/// or a quarter of its `maxMemory` when less). A query's joins on ids and its evaluator each
/// have its limit to themselves (#189), so each query gets half, and the queries a request
/// runs at once share the rest ([`View::share`]): with the whole limit per query, a tile of
/// 31 collections read on 4 threads held up to eight times it (about 9 GB with
/// `--query-memory 1G`). Past it a query fails with 503 instead of taking the server's
/// memory.
pub(crate) fn map_view(state: &State, entry: &Entry, mut view: View) -> View {
    facet_budget(state, entry);
    let process = || tripletrail::store::memory_limit().map(|b| b as u64);
    let whole = view
        .query_memory
        .filter(|&b| b > 0)
        .or_else(process)
        .unwrap_or(Budget::of(state, entry).limit as u64);
    view.query_memory = Some((whole / 2).max(1));
    view
}

/// Sets the budget of `entry`'s facet indexes from its limits as they are now (#809, #796):
/// see [`crate::facet_index::budget`].
pub(crate) fn facet_budget(state: &State, entry: &Entry) {
    let quota = crate::limits::Limits::of(state, &entry.name).max_memory;
    crate::facet_index::set_budget(entry, crate::facet_index::budget(quota));
}

/// What the tile builds of a dataset may hold at once (#633): the geometries they read and
/// the copies they draw, roughly. A build takes its part before it draws a layer and gives it
/// back when it is done, so a tile with very large geometries, or many low-zoom tiles asked
/// for at once, are refused rather than grow the server's memory without a bound.
pub(crate) struct Budget {
    held: Arc<std::sync::atomic::AtomicUsize>,
    limit: usize,
}

impl Budget {
    /// The budget of `entry`'s tile builds: [`BUILD_BYTES`], or a quarter of its memory quota
    /// when that is less.
    pub(crate) fn of(state: &State, entry: &Entry) -> Self {
        let quota = crate::limits::Limits::of(state, &entry.name).max_memory;
        Self {
            held: Arc::clone(&entry.map.tiles.building),
            limit: quota.map_or(BUILD_BYTES, |q| {
                usize::try_from(q / 4).map_or(BUILD_BYTES, |q| q.min(BUILD_BYTES))
            }),
        }
    }

    /// No budget, for the tests that compare the ways a layer is drawn.
    #[cfg(test)]
    pub(crate) fn unlimited() -> Self {
        Self {
            held: Arc::default(),
            limit: usize::MAX,
        }
    }

    /// Takes `bytes` for drawing layer `id` of tile `z`/`x`/`y`, until the answer is dropped:
    /// 413 when the build alone needs more than the budget, 503 when the other builds of the
    /// dataset hold the rest of it now.
    fn take(&self, bytes: usize, id: &str, z: u32, x: u32, y: u32) -> Result<Taken, HttpError> {
        let mut taken = Taken {
            held: Arc::clone(&self.held),
            bytes: 0,
        };
        taken.grow(self, bytes, id, z, x, y)?;
        Ok(taken)
    }
}

#[cfg(test)]
thread_local! {
    /// The rows [`drawn_in_tile`] has read on this thread, for the tests (#633).
    pub(crate) static ROWS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A tile build's part of its dataset's [`Budget`], given back when dropped.
pub(crate) struct Taken {
    held: Arc<std::sync::atomic::AtomicUsize>,
    bytes: usize,
}

impl Taken {
    /// Takes `more` bytes of `budget` too, as [`Budget::take`].
    fn grow(
        &mut self,
        budget: &Budget,
        more: usize,
        id: &str,
        z: u32,
        x: u32,
        y: u32,
    ) -> Result<(), HttpError> {
        use std::sync::atomic::Ordering;
        let mine = self.bytes.saturating_add(more);
        let before = self.held.fetch_add(more, Ordering::Relaxed);
        if before.saturating_add(more) <= budget.limit {
            self.bytes = mine;
            return Ok(());
        }
        self.held.fetch_sub(more, Ordering::Relaxed);
        let mb = |b: usize| b.div_ceil(1 << 20);
        if mine > budget.limit {
            return Err(HttpError(
                413,
                format!(
                    "Drawing {id} in tile {z}/{x}/{y} needs about {} MB, more than the {} MB the                      dataset's tile builds may hold: zoom in, or give the collection an                      tts:minZoom in the dataset's shapes",
                    mb(mine),
                    mb(budget.limit)
                ),
            ));
        }
        Err(HttpError(
            503,
            format!(
                "Other tile builds of the dataset hold {} of the {} MB they may hold at once:                  ask for tile {z}/{x}/{y} again shortly",
                mb(before.saturating_sub(self.bytes)),
                mb(budget.limit)
            ),
        ))
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        self.held
            .fetch_sub(self.bytes, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(test)]
mod budget_tests {
    use super::Budget;

    /// A build alone past the budget is a 413; one that fits but finds the rest held by other
    /// builds is a 503; what a build held is given back when it is done (#633).
    #[test]
    fn a_build_takes_its_part_and_gives_it_back() {
        let budget = Budget {
            held: Default::default(),
            limit: 100,
        };
        let first = budget.take(60, "c", 3, 4, 2).unwrap();
        assert_eq!(budget.take(60, "c", 3, 4, 2).err().unwrap().0, 503);
        assert_eq!(budget.take(150, "c", 3, 4, 2).err().unwrap().0, 413);
        let mut second = budget.take(30, "c", 3, 4, 2).unwrap();
        assert_eq!(second.grow(&budget, 20, "c", 3, 4, 2).unwrap_err().0, 503);
        assert_eq!(second.grow(&budget, 80, "c", 3, 4, 2).unwrap_err().0, 413);
        drop(first);
        second.grow(&budget, 20, "c", 3, 4, 2).unwrap();
        drop(second);
        assert_eq!(budget.held.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert!(budget.take(100, "c", 3, 4, 2).is_ok());
    }

    /// A tile's query rows take their WKT from the budget as they are read (#633): a build
    /// past it stops reading at once, not after holding every row's geometry.
    #[test]
    fn a_build_past_the_budget_stops_reading_rows() {
        use std::sync::Arc;
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let mut ttl = String::from(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
        );
        for i in 0..300 {
            let (x, y) = (4.0 + (i % 20) as f64 * 0.01, 50.0 + (i / 20) as f64 * 0.01);
            ttl.push_str(&format!(
                "ex:l{i} a ex:Line ; geo:hasGeometry [ geo:asWKT \"LINESTRING({x} {y}, {} {})\"^^geo:wktLiteral ] .\n",
                x + 0.004,
                y + 0.004
            ));
        }
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options::default(),
        )
        .unwrap();
        let state = Arc::clone(&server.state);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let (collections, _) =
            crate::ogc::fresh_collections(&state, &entry, super::Reader::Map).unwrap();
        let view = crate::View::default();
        let read = |limit: usize| {
            super::ROWS_READ.with(|n| n.set(0));
            let budget = Budget {
                held: Default::default(),
                limit,
            };
            let answer = super::drawn_in_tile(
                &entry,
                &[&collections[0]],
                None,
                "",
                0,
                0,
                0,
                None,
                &view,
                &budget,
            )
            .map(|(drawn, taken)| (drawn.values().map(Vec::len).sum::<usize>(), taken.bytes));
            (answer, super::ROWS_READ.with(std::cell::Cell::get))
        };
        let (all, rows) = read(usize::MAX);
        let (features, bytes) = all.unwrap();
        assert_eq!((features, rows), (300, 300));
        // Each WKT is about 60 bytes: a budget of 2,000 is passed after about 35 rows.
        assert!(bytes > 2_000, "{bytes}");
        let (refused, rows) = read(2_000);
        assert_eq!(refused.unwrap_err().0, 413);
        assert!(rows < 60, "read {rows} rows before the refusal");
    }
}

/// Bytes a build holds for drawing `g`, roughly: the geometry and the copies it draws in the
/// tile (projected, then clipped and simplified).
fn drawing_bytes(g: &tripletrail::geo::Geom) -> usize {
    use geo::CoordsIter;
    64 + 3 * 16 * g.geometry.coords_count()
}

/// The layers of collections that share a geometry path, from one query.
#[allow(clippy::too_many_arguments)]
fn group_tiles(
    entry: &Entry,
    group: &[&Collection],
    only: Option<&[&str]>,
    filter: &str,
    color: Option<(&str, Carries)>,
    props: &[(&str, &str, Carries)],
    z: u32,
    x: u32,
    y: u32,
    timeout: Option<Duration>,
    view: &View,
    budget: &Budget,
) -> Result<Layers, HttpError> {
    // The WKT the rows kept is taken from the budget as they are read (#633).
    let (mut drawn, mut taken) =
        drawn_in_tile(entry, group, only, filter, z, x, y, timeout, view, budget)?;
    let mut out = Vec::new();
    for collection in group {
        let order = drawn.remove(collection.id.as_str()).unwrap_or_default();
        if order.len() > MAX_FEATURES {
            return Err(too_many(&collection.id, z, x, y));
        }
        // The colouring facet's value of each feature, then those of the `prop.` facets.
        let names: Vec<&NamedNode> = order.iter().map(|(f, _)| f).collect();
        let colored = match color {
            Some((bind, carries)) => feature_values(entry, &names, bind, carries, timeout, view)?,
            None => HashMap::new(),
        };
        let mut propped = Vec::with_capacity(props.len());
        for (key, bind, carries) in props {
            propped.push((
                *key,
                feature_values(entry, &names, bind, *carries, timeout, view)?,
            ));
        }
        let features = order
            .iter()
            .map(|(f, w)| {
                let mut extra = Vec::new();
                if let Some(value) = colored.get(f) {
                    extra.push(("value", value.clone()));
                }
                for (key, values) in &propped {
                    if let Some(value) = values.get(f) {
                        extra.push((*key, value.clone()));
                    }
                }
                Drawn {
                    iri: f.as_str(),
                    geometry: parse_wkt_literal(w),
                    extra,
                }
            })
            .collect::<Vec<_>>();
        let drawing = features
            .iter()
            .filter_map(|d| d.geometry.as_deref())
            .map(drawing_bytes)
            .sum();
        taken.grow(budget, drawing, &collection.id, z, x, y)?;
        out.push((
            collection.id.clone(),
            view.step("encode", || {
                encode_layer(&collection.id, features, z, x, y, merge_below(collection))
            })?,
        ));
    }
    Ok(out)
}

/// The features a text filter's `pattern` (over `?f`, [`Scope::search`]) finds, each once,
/// for a tile to test in its layers' facet indexes (#771): as many as the text index matches,
/// where the tile's query read every feature of the collection (400,000 tracks for a
/// zoomed-out tile took about 9 GB). What they hold is taken from the tile builds' budget
/// ([`Budget`]) until the tile is made, and the query runs under the request's query memory.
fn text_matches(
    entry: &Entry,
    search: &matches::Search,
    timeout: Option<Duration>,
    view: &View,
    budget: &Budget,
    id: &str,
    (z, x, y): (u32, u32, u32),
) -> Result<(HashSet<Arc<str>>, Taken), HttpError> {
    let mut taken = budget.take(0, id, z, x, y)?;
    let step = TAKE_STEP.min(budget.limit / 8).max(1);
    let mut pending = 0;
    let found = matches::find(entry, view, search, timeout, &mut |bytes| {
        pending += bytes;
        if pending >= step {
            taken.grow(budget, pending, id, z, x, y)?;
            pending = 0;
        }
        Ok(())
    })?;
    taken.grow(budget, pending, id, z, x, y)?;
    Ok((found, taken))
}

/// The features at `base` in `index` that a text search found (`found`, shared, #935; every
/// one without a search, #1544) and that pass `filter`'s other tests there, as a tile tests
/// them ([`index_tile`]). None when the index cannot test `filter`.
fn kept_in_index(
    index: &crate::facet_index::Index,
    base: &[u32],
    found: Option<&HashSet<Arc<str>>>,
    filter: &Filter,
) -> Option<Vec<u32>> {
    let tests = filter.tests.as_deref()?;
    if !filter.answered_by(index) {
        return None;
    }
    Some(
        base.iter()
            .copied()
            .filter(|&i| {
                found.is_none_or(|found| found.contains(index.iri(i)))
                    && tests.iter().all(|test| {
                        let values = index.values_at(test.key(), i).unwrap_or_default();
                        test.passes(&values)
                    })
            })
            .collect(),
    )
}

/// The layer of `collection` drawn from its facet index (#599): the features at `positions`
/// (those whose boxes meet the tile's window) with the geometry each draws there, as
/// [`group_tiles`] encodes the rows of its query. None when a geometry's window test cannot
/// be made: the layer is then read with the query.
#[allow(clippy::too_many_arguments)]
fn index_tile(
    collection: &Collection,
    index: &crate::facet_index::Index,
    positions: &[u32],
    filter: Option<&Filter>,
    among: Option<&HashSet<Arc<str>>>,
    z: u32,
    x: u32,
    y: u32,
    budget: &Budget,
) -> Result<Option<Vec<u8>>, HttpError> {
    let window = tripletrail::geo::parse_wkt_literal_uncached(
        &Literal::new_typed_literal(tile_window(z, x, y), NamedNode::new_unchecked(WKT)).into(),
    )
    .ok_or_else(|| HttpError(500, "Could not build the tile's window".to_owned()))?;
    let mut features = Vec::with_capacity(positions.len());
    let tests = filter.and_then(|f| f.tests.as_deref()).unwrap_or_default();
    // The facets whose values the features carry: `value` from `color.`, then `prop.`'s.
    let mut carried: Vec<(&str, &str, Carries)> = Vec::new();
    if let Some(f) = filter {
        if let (Some(key), Some((_, carries))) = (&f.color_key, &f.color) {
            carried.push(("value", key.as_str(), *carries));
        }
        for (key, _, carries) in &f.props {
            carried.push((key.as_str(), key.as_str(), *carries));
        }
    }
    // A `bbox`'s window, tested on the features' boxes and geometries (#868).
    let bbox = match filter.and_then(|f| f.window.as_deref()) {
        Some(wkt) => match crate::facet_index::Window::of(wkt) {
            Some(w) => Some(w),
            None => return Ok(None),
        },
        None => None,
    };
    let mut passing: Vec<u32> = Vec::new();
    for &i in positions {
        let kept = among.is_none_or(|m| m.contains(index.iri(i)))
            && tests.iter().all(|test| {
                let values = index.values_at(test.key(), i).unwrap_or_default();
                test.passes(&values)
            });
        if !kept {
            continue;
        }
        match bbox.as_ref().map(|w| index.meets(i, w)) {
            None | Some(Some(true)) => passing.push(i),
            Some(Some(false)) => {}
            Some(None) => return Ok(None),
        }
    }
    if passing.len() > MAX_FEATURES {
        // One per pixel of the tile by the centre of the feature's box, then per two pixels
        // and so on (#597): a spread of the layer, where the first ones were a region of it.
        let (minx, miny, maxx, maxy) = bounds(z, x, y, 0.0);
        let centres: Vec<(f64, f64)> = passing
            .iter()
            .map(|&i| {
                index.box_at(i).map_or((f64::NAN, f64::NAN), |r| {
                    let (mx, my) = mercator(r.center().x, r.center().y);
                    (
                        (mx - minx) / (maxx - minx) * 256.0,
                        (maxy - my) / (maxy - miny) * 256.0,
                    )
                })
            })
            .collect();
        let keep = thinned(&centres, 1.0);
        passing = keep.into_iter().map(|k| passing[k]).collect();
    }
    for i in passing {
        let g = match index.drawn_in(i, &window) {
            Ok(Some(g)) => g,
            Ok(None) => continue,
            Err(()) => return Ok(None),
        };
        let mut extra = Vec::new();
        for (name, key, carries) in &carried {
            let values = index.values_at(key, i).unwrap_or_default();
            if let Some(value) = carried_value(&values, *carries) {
                extra.push((*name, value));
            }
        }
        features.push(Drawn {
            iri: index.iri(i),
            geometry: Some(Arc::clone(g)),
            extra,
        });
    }
    // The geometries are the index's; the copies drawn of them are the build's (#633).
    let drawing = features
        .iter()
        .filter_map(|d| d.geometry.as_deref())
        .map(drawing_bytes)
        .sum();
    let _taken = budget.take(drawing, &collection.id, z, x, y)?;
    encode_layer(&collection.id, features, z, x, y, merge_below(collection)).map(Some)
}

/// The value a tile carries of a feature's `values` of a facet, as [`feature_values`] reads
/// it (#600), by [`Carries`]; None without one.
fn carried_value(values: &[&Term], carries: Carries) -> Option<String> {
    if carries == Carries::Combination {
        return combination(values.iter().copied());
    }
    if carries == Carries::Highest {
        // `MAX` orders equal numbers by lexical form, then datatype (Jena's order, #517):
        // of 140 and 140.0 it gives 140.0.
        let mut best: Option<(f64, &str, &str)> = None;
        for v in values {
            if let (Some(n), Term::Literal(l)) = (number(v), v) {
                let this = (n, l.value(), l.datatype().as_str());
                if best.is_none_or(|b| n > b.0 || (n == b.0 && (this.1, this.2) > (b.1, b.2))) {
                    best = Some(this);
                }
            }
        }
        return best.map(|(_, text, _)| crate::numbers::plain(text).unwrap_or(text.to_owned()));
    }
    let mut texts: Vec<_> = values
        .iter()
        .filter_map(|v| crate::numbers::value_text(v))
        .collect();
    texts.sort_unstable();
    texts.dedup();
    match texts.as_slice() {
        [] => None,
        [one] => Some(one.to_string()),
        _ => Some(MIXED.to_owned()),
    }
}

/// A feature of a layer: its IRI, the geometry it draws (None when its WKT did not parse:
/// left out), and the properties a filter adds (`value`, those of `prop.`).
struct Drawn<'a> {
    iri: &'a str,
    geometry: Option<Arc<tripletrail::geo::Geom>>,
    extra: Vec<(&'a str, String)>,
}

/// The zoom below which `collection`'s small features share their pixel (#597): its
/// `tts:mergeBelow`, else [`MERGE_BELOW`].
fn merge_below(collection: &Collection) -> u32 {
    collection.merge_below.unwrap_or(MERGE_BELOW)
}

/// The shape of a tile geometry as numbers, equal for two geometries exactly when they are
/// (the same kinds of parts, with the same coordinates), to find the features drawn on the same
/// pixels without writing each out as text (#871).
fn shape_key(g: &geo::Geometry<f64>) -> Vec<u64> {
    use geo::{Coord, Geometry, LineString, Polygon};
    fn line(l: &LineString<f64>, key: &mut Vec<u64>) {
        key.push(l.0.len() as u64);
        for c in &l.0 {
            coord(*c, key);
        }
    }
    fn coord(c: Coord<f64>, key: &mut Vec<u64>) {
        key.extend([c.x.to_bits(), c.y.to_bits()]);
    }
    fn polygon(p: &Polygon<f64>, key: &mut Vec<u64>) {
        line(p.exterior(), key);
        key.push(p.interiors().len() as u64);
        for r in p.interiors() {
            line(r, key);
        }
    }
    let mut key = Vec::new();
    match g {
        Geometry::Point(p) => {
            key.push(0);
            coord(p.0, &mut key);
        }
        Geometry::MultiPoint(m) => {
            key.extend([1, m.0.len() as u64]);
            for p in &m.0 {
                coord(p.0, &mut key);
            }
        }
        Geometry::LineString(l) => {
            key.push(2);
            line(l, &mut key);
        }
        Geometry::MultiLineString(m) => {
            key.extend([3, m.0.len() as u64]);
            for l in &m.0 {
                line(l, &mut key);
            }
        }
        Geometry::Polygon(p) => {
            key.push(4);
            polygon(p, &mut key);
        }
        Geometry::MultiPolygon(m) => {
            key.extend([5, m.0.len() as u64]);
            for p in &m.0 {
                polygon(p, &mut key);
            }
        }
        // Not in a tile: their text, as before.
        other => {
            key.push(6);
            key.extend(format!("{other:?}").bytes().map(u64::from));
        }
    }
    key
}

/// The layer `id` of tile `z`/`x`/`y` with `order`'s features; below zoom `merge_below`, one
/// feature smaller than a pixel per pixel (#597).
fn encode_layer(
    id: &str,
    mut order: Vec<Drawn<'_>>,
    z: u32,
    x: u32,
    y: u32,
    merge_below: u32,
) -> Result<Vec<u8>, HttpError> {
    use geo::BoundingRect;
    if order.len() > MAX_FEATURES {
        return Err(too_many(id, z, x, y));
    }
    let (x1, y1, x2, y2) = bounds(z, x, y, 0.0);
    let tile_bounds = Term::from(Literal::new_typed_literal(
        format!("<{EPSG3857}> POLYGON(({x1} {y1}, {x2} {y1}, {x2} {y2}, {x1} {y2}, {x1} {y1}))"),
        NamedNode::new_unchecked(WKT),
    ));
    let tile_bounds = parse_wkt_literal(&tile_bounds)
        .ok_or_else(|| HttpError(500, "Could not build the tile's bounds".to_owned()))?;
    // Detail finer than this many tile units is dropped; deep zooms keep all of it.
    let tolerance = if z < SIMPLIFY_BELOW {
        SIMPLIFY_UNITS
    } else {
        0.0
    };
    let low = z < LOW_ZOOM_BELOW && order.len() > CROWDED;
    // Below MERGE_BELOW, features under a pixel share it (#597).
    let merge = !low && (LOW_ZOOM_BELOW..merge_below).contains(&z);
    let (extent, buffer) = if low {
        (LOW_EXTENT, BUFFER * LOW_EXTENT / EXTENT)
    } else {
        (EXTENT, BUFFER)
    };
    // By IRI, so a tile has the same bytes whatever order the query gave the rows in
    // (which differs between stores and runs).
    order.sort_unstable_by(|a, b| a.iri.cmp(b.iri));
    let mut features = Vec::with_capacity(order.len());
    // At low zooms, the index in `features` of the feature at each position, so a later one
    // there replaces it.
    let mut at: HashMap<Vec<u64>, usize> = HashMap::new();
    // Below MERGE_BELOW, the index in `features` of the small feature in each pixel.
    let mut in_pixel: HashMap<(i64, i64), usize> = HashMap::new();
    for f in &order {
        let Some(geometry) = &f.geometry else {
            continue;
        };
        let Some(geometry) = as_mvt_geom_simplified(
            geometry,
            &tile_bounds,
            f64::from(extent),
            f64::from(buffer),
            true,
            tolerance,
        ) else {
            continue;
        };
        let rect = geometry.bounding_rect();
        let centre = rect.map_or((0.0, 0.0), |r| (r.center().x, r.center().y));
        // A feature that fits in a pixel, at the zooms that merge them.
        let small = merge && rect.is_some_and(|r| r.width() < PIXEL && r.height() < PIXEL);
        let replaces = if low {
            // In whole tile units already: equal shapes are drawn on the same pixels.
            let key = shape_key(&geometry);
            match at.get(&key) {
                Some(i) => Some(*i),
                None => {
                    at.insert(key, features.len());
                    None
                }
            }
        } else if small {
            let key = cell(centre, PIXEL);
            match in_pixel.get(&key) {
                Some(i) => Some(*i),
                None => {
                    in_pixel.insert(key, features.len());
                    None
                }
            }
        } else {
            None
        };
        let numbered = low || small;
        let mut properties = if numbered {
            // No IRI: the feature's number instead (#261), which
            // `/{ds}/tiles/iris/{collection}` turns back into it. Most of a generalised
            // tile's bytes were IRIs; RINF Atlas sends a number too.
            Vec::new()
        } else {
            vec![("iri".to_owned(), Literal::new_simple_literal(f.iri).into())]
        };
        for (key, value) in &f.extra {
            properties.push((
                (*key).to_owned(),
                Literal::new_simple_literal(value.as_str()).into(),
            ));
        }
        let feature = Feature {
            geometry,
            id: numbered.then(|| feature_number(f.iri)),
            properties,
        };
        match replaces {
            Some(i) => features[i] = feature,
            None => features.push(feature),
        }
    }
    Ok(encode_tile(id, extent, &features))
}

/// The cell of side `side` tile units that `point` falls in.
fn cell((x, y): (f64, f64), side: f64) -> (i64, i64) {
    ((x / side).floor() as i64, (y / side).floor() as i64)
}

/// The positions in `centres` kept to thin a layer to at most [`MAX_FEATURES`] (#597): one
/// per cell of `side` units (the last there), then of twice that, and so on until they fit;
/// in order. A centre that is not a number (a feature without a box) shares one cell.
fn thinned(centres: &[(f64, f64)], side: f64) -> Vec<usize> {
    if centres.len() <= MAX_FEATURES {
        return (0..centres.len()).collect();
    }
    let mut side = side;
    loop {
        let mut last: HashMap<(i64, i64), usize> = HashMap::new();
        for (i, c) in centres.iter().enumerate() {
            last.insert(cell(*c, side), i);
        }
        if last.len() <= MAX_FEATURES {
            let mut keep: Vec<usize> = last.into_values().collect();
            keep.sort_unstable();
            return keep;
        }
        side *= 2.0;
    }
}

/// The Web Mercator point of `lon lat`, as [`lon_lat`] turns it back.
fn mercator(lon: f64, lat: f64) -> (f64, f64) {
    let lat = lat.clamp(-85.06, 85.06).to_radians();
    (
        lon / 180.0 * HALF,
        lat.tan().asinh() / std::f64::consts::PI * HALF,
    )
}

/// The features each collection draws in a tile, with the WKT each draws.
type Rows = HashMap<String, Vec<(NamedNode, Term)>>;

/// The features each collection of `group` draws in tile `z`/`x`/`y`, with the geometry
/// drawn of each (#316): what [`group_tiles`] encodes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn drawn_in_tile(
    entry: &Entry,
    group: &[&Collection],
    only: Option<&[&str]>,
    filter: &str,
    z: u32,
    x: u32,
    y: u32,
    timeout: Option<Duration>,
    view: &View,
    budget: &Budget,
) -> Result<(Rows, Taken), HttpError> {
    let window = tile_window(z, x, y);
    let mut classes: Vec<&NamedNode> = group.iter().map(|c| &c.class).collect();
    classes.sort();
    classes.dedup();
    let limit = MAX_FEATURES * classes.len();
    // Classes without an instance are left out of the query, and with none left there is
    // nothing to read (#558). On a store that cannot say when its data changed, nothing is
    // counted and every class is read from the window.
    let sizes = class_sizes(entry, &classes, timeout)?;
    let values: Vec<String> = classes
        .iter()
        .enumerate()
        .filter(|(i, _)| sizes.as_ref().is_none_or(|n| n[*i] > 0))
        .map(|(_, c)| c.to_string())
        .collect();
    let mut ways = group[0].geometry.near(entry, view, "?f", &window);
    // The features near the tile, when the facet index tells them (#557): the instances a
    // narrowed way names cut to them, and a few of them named first. Many named made the
    // query slower than the spatial index's candidates (435 hot axle box detectors in a tile
    // of Zurich: 0.33 s).
    let only = match only {
        Some(names) => {
            ways = ways.among(&names.iter().copied().collect());
            if names.len() <= NAMED_IN_TILE {
                format!("VALUES ?f {{ {} }} ", names.join(" "))
            } else {
                String::new()
            }
        }
        None => String::new(),
    };
    // Few instances: the classes first, and each instance's geometry checked against the
    // window (#558), unless a few features near the tile are named first (#557).
    let few = sizes
        .as_ref()
        .is_none_or(|n| n.iter().sum::<u64>() <= CLASS_FIRST_BELOW);
    let class_first = only.is_empty() && sizes.is_some() && few;
    let intersects = format!("FILTER(<{GEOF}sfIntersects>(?w, \"{window}\"^^<{WKT}>))");
    // The WKT kept, taken from the budget as the rows are read (#633), in steps: a build past
    // it stops reading at once.
    let mut taken = budget.take(0, &group[0].id, z, x, y)?;
    let step = TAKE_STEP.min(budget.limit / 8).max(1);
    let mut kept: usize = 0;
    // Per class, one geometry per feature: of the first alternative of the path with one, the
    // most detailed, as the items do (#316).
    let mut by_class: HashMap<NamedNode, (Vec<NamedNode>, Chosen)> = HashMap::new();
    if !values.is_empty() {
        // Few instances: the classes first (#558). Else the features named or the window
        // first, so the spatial index picks the candidates, and the classes a check on each:
        // read first, RINF's 289,000 running tracks took 0.9 s of a z12 tile whose window
        // holds 200 of them (#558). One class of few instances, or uncounted (a store without
        // a generation), is bound: `FILTER(?c IN (…))` took 0.69 s instead of 0.09 s on 435
        // hot axle box detectors near Paris at z9. A large one is a filter.
        let check = if class_first && values.len() > 1 {
            format!("VALUES ?c {{ {} }} ?f a ?c .", values.join(" "))
        } else if few && values.len() == 1 {
            format!("?f a {0} . BIND({0} AS ?c)", values[0])
        } else {
            format!("?f a ?c . FILTER(?c IN ({}))", values.join(", "))
        };
        // The classes inside each alternative of the geometry's path, beside its window: outside
        // the alternatives' union, the union was read whole before the join, every geometry
        // in the window of every class (#603: a z3 tile of RINF's sections of line read
        // 378,000 rows for 44,000, in 3.4 s and 500 MB instead of 0.6 s and none).
        let pattern = ways.ranked("?f", "?w", &format!("{intersects} {check}"), "?r");
        let query = format!(
            "SELECT ?c ?f ?w ?r WHERE {{ {only}{pattern}{filter} }} LIMIT {}",
            limit + 1
        );
        let mut rows = 0;
        crate::ogc::try_each_row(entry, &query, timeout, view, |row| {
            #[cfg(test)]
            ROWS_READ.with(|n| n.set(n.get() + 1));
            rows += 1;
            if rows > limit {
                // The rows come in no order: the ones read are a region of the tile, not a
                // spread of it (#597). Thinned tiles are drawn from the facet index alone.
                return Err(too_many(&group[0].id, z, x, y));
            }
            if kept >= taken.bytes + step {
                taken.grow(budget, kept - taken.bytes, &group[0].id, z, x, y)?;
            }
            let (Some(Term::NamedNode(c)), Some(Term::NamedNode(f)), Some(w @ Term::Literal(l))) =
                (&row[0], &row[1], &row[2])
            else {
                return Ok(());
            };
            let rank = match &row[3] {
                Some(Term::Literal(r)) => r.value().parse().unwrap_or(0),
                _ => 0,
            };
            let (order, chosen) = by_class.entry(c.clone()).or_default();
            match chosen.get(f) {
                None => {
                    order.push(f.clone());
                    kept += l.value().len();
                    chosen.insert(f.clone(), (rank, w.clone()));
                }
                Some((old_rank, Term::Literal(old))) => {
                    let (a, b) = (detail(l.value()), detail(old.value()));
                    if rank < *old_rank
                        || (rank == *old_rank && (a > b || (a == b && l.value() < old.value())))
                    {
                        // The kept WKT replaced: only the difference counts.
                        kept = (kept + l.value().len()).saturating_sub(old.value().len());
                        chosen.insert(f.clone(), (rank, w.clone()));
                    }
                }
                Some(_) => {}
            }
            Ok(())
        })?;
    }
    // A feature kept with a later alternative's geometry whose earlier alternative gives it one
    // outside the tile is not drawn here: it is drawn where that one is.
    let mut later: HashMap<Rank, Vec<String>> = HashMap::new();
    for (_, chosen) in by_class.values() {
        for (f, (rank, _)) in chosen {
            if ways.earlier("?f", *rank).is_some() {
                later.entry(*rank).or_default().push(f.to_string());
            }
        }
    }
    let mut elsewhere: HashSet<NamedNode> = HashSet::new();
    for (rank, features) in later {
        let Some(earlier) = ways.earlier("?f", rank) else {
            continue;
        };
        for chunk in features.chunks(MAX_FEATURES) {
            let query = format!(
                "SELECT DISTINCT ?f WHERE {{ VALUES ?f {{ {} }} {earlier} }}",
                chunk.join(" ")
            );
            for row in run(entry, &query, timeout, view)? {
                if let Some(Term::NamedNode(f)) = &row[0] {
                    elsewhere.insert(f.clone());
                }
            }
        }
    }
    if !elsewhere.is_empty() {
        for (order, chosen) in by_class.values_mut() {
            order.retain(|f| !elsewhere.contains(f));
            chosen.retain(|f, _| !elsewhere.contains(f));
        }
    }
    // A collection that leaves out the instances of more specific ones (#448) leaves them out
    // of its layer: those of the tile's features that are.
    let mut left_out: HashMap<&str, HashSet<NamedNode>> = HashMap::new();
    for collection in group.iter().filter(|c| !c.excludes.is_empty()) {
        let Some((order, _)) = by_class.get(&collection.class) else {
            continue;
        };
        let others: Vec<String> = collection
            .excludes
            .iter()
            .map(ToString::to_string)
            .collect();
        let mut gone = HashSet::new();
        for chunk in order.chunks(MAX_FEATURES) {
            let names: Vec<String> = chunk.iter().map(ToString::to_string).collect();
            let query = format!(
                "SELECT DISTINCT ?f WHERE {{ VALUES ?f {{ {} }} ?f a ?ttMoreSpecific \
                 VALUES ?ttMoreSpecific {{ {} }} }}",
                names.join(" "),
                others.join(" ")
            );
            for row in run(entry, &query, timeout, view)? {
                if let Some(Term::NamedNode(f)) = &row[0] {
                    gone.insert(f.clone());
                }
            }
        }
        left_out.insert(collection.id.as_str(), gone);
    }
    let mut out: HashMap<String, Vec<(NamedNode, Term)>> = HashMap::new();
    for collection in group {
        let empty = (Vec::new(), HashMap::new());
        let (order, chosen) = by_class.get(&collection.class).unwrap_or(&empty);
        let gone = left_out.get(collection.id.as_str());
        let drawn = order
            .iter()
            .filter(|f| gone.is_none_or(|g| !g.contains(*f)))
            .filter_map(|f| Some((f.clone(), chosen.get(f)?.1.clone())))
            .collect();
        out.insert(collection.id.clone(), drawn);
    }
    if kept > taken.bytes {
        taken.grow(budget, kept - taken.bytes, &group[0].id, z, x, y)?;
    }
    Ok((out, taken))
}

/// Instances of the tile's classes up to which a tile reads the classes first (#558). On RINF,
/// classes of up to 38,000 instances (operational points) are read faster that way at every
/// zoom, and the 289,000 running tracks faster from the window.
const CLASS_FIRST_BELOW: u64 = 100_000;

/// Dataset and class: the store generation counted at, and the class's instances.
type ClassSizes = HashMap<(u64, NamedNode), (u64, u64)>;
/// Instances of classes per dataset (#558). A class with instances keeps its count across
/// writes, as the count only chooses how a tile is read; a class with none is counted again
/// after each write, cheaply, so the first instance a write adds is drawn.
/// Class sizes kept at most.
const CLASS_SIZES_KEPT: usize = 10_000;

/// The instances of each of `classes` in the dataset: in its default graph or in its named
/// graphs taken together, whichever holds more (under a union default graph the two are the
/// same instances, and their sum read RINF's 53,679 hot axle box detectors as over 100,000),
/// whoever asks: the counts only choose how a
/// tile is read, and a class with no instance anywhere has none for any caller, whatever graphs
/// the caller may read or the request names. Counting RINF's large classes again after each
/// write made the 9 tiles after it take 8 to 11 s instead of 2.5 to 3 s. `None` on a store
/// without a generation to keep them by.
fn class_sizes(
    entry: &Entry,
    classes: &[&NamedNode],
    timeout: Option<Duration>,
) -> Result<Option<Vec<u64>>, HttpError> {
    let generation = match entry.engine.store() {
        tripletrail::store::Dataset::TripleTrail(store) => store.generation(),
        _ => return Ok(None),
    };
    let key = |c: &NamedNode| (entry.id, c.clone());
    let mut known: HashMap<&NamedNode, u64> = HashMap::new();
    {
        let kept = entry
            .map
            .tiles
            .class_sizes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for c in classes {
            match kept.get(&key(c)) {
                Some(&(_, n)) if n > 0 => {
                    known.insert(c, n);
                }
                Some(&(at, 0)) if at == generation => {
                    known.insert(c, 0);
                }
                _ => {}
            }
        }
    }
    let missing: Vec<&NamedNode> = classes
        .iter()
        .copied()
        .filter(|c| !known.contains_key(c))
        .collect();
    if !missing.is_empty() {
        // Each class a constant in its own counts: with `VALUES ?c` one count took 0.7 to 0.9 s
        // on RINF whatever the class's size, as a constant 10 ms.
        let parts: Vec<String> = missing
            .iter()
            .map(|c| {
                format!(
                    "{{ {{ SELECT (COUNT(?f) AS ?d) WHERE {{ ?f a {c} }} }} \
                     {{ SELECT (COUNT(?h) AS ?n) WHERE {{ GRAPH ?g {{ ?h a {c} }} }} }} \
                     BIND({c} AS ?c) }}"
                )
            })
            .collect();
        let query = format!("SELECT ?c ?d ?n WHERE {{ {} }}", parts.join(" UNION "));
        let everything = View::default();
        let count = |t: &Option<Term>| match t {
            Some(Term::Literal(n)) => n.value().parse().unwrap_or(u64::MAX),
            _ => 0,
        };
        let mut counted: HashMap<NamedNode, u64> = HashMap::new();
        for row in run(entry, &query, timeout, &everything)? {
            if let Some(Term::NamedNode(c)) = &row[0] {
                counted.insert(c.clone(), count(&row[1]).max(count(&row[2])));
            }
        }
        let mut kept = entry
            .map
            .tiles
            .class_sizes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if kept.len() + missing.len() > CLASS_SIZES_KEPT {
            kept.clear();
        }
        for c in missing {
            let n = counted.get(c).copied().unwrap_or(0);
            kept.insert(key(c), (generation, n));
            known.insert(c, n);
        }
    }
    Ok(Some(classes.iter().map(|c| known[c]).collect()))
}

/// Bits of a feature's number: two features of a class of a million share one about once
/// in two classes.
const NUMBER_BITS: u32 = 40;

/// The number a generalised tile gives a feature in place of its IRI (#261): the low 40 bits
/// of the IRI's 64-bit FNV-1a hash. The same in every store and version, so a cached tile
/// stays right; the Map page computes it too, to outline a feature it has the IRI of.
pub(crate) fn feature_number(iri: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in iri.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash & ((1 << NUMBER_BITS) - 1)
}

/// Numbers asked of `/{ds}/tiles/iris/{collection}` at most.
const MAX_NUMBERS: usize = 1000;

/// `/{ds}/tiles/iris/{collection}?id=N&id=M`: the IRIs of the collection's features with
/// those numbers, as `{"N": [IRI, …]}` (two IRIs share a number only rarely; a number no
/// feature has is left out).
fn iris_of_numbers(
    entry: &Entry,
    collection: &Collection,
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
) -> Result<serde_json::Value, HttpError> {
    let mut wanted: HashMap<u64, Vec<String>> = HashMap::new();
    for (k, v) in &params.0 {
        if k != "id" {
            continue;
        }
        let n = v
            .parse::<u64>()
            .map_err(|_| HttpError::bad_request("id must be a whole number"))?;
        wanted.entry(n).or_default();
    }
    if wanted.is_empty() {
        return Err(HttpError::bad_request("Name the features: id=N, repeated"));
    }
    if wanted.len() > MAX_NUMBERS {
        return Err(HttpError::bad_request(format!(
            "More than {MAX_NUMBERS} ids"
        )));
    }
    let query = format!(
        "SELECT ?f WHERE {{ {} FILTER(isIRI(?f)) }}",
        collection.members("?f")
    );
    for row in run(entry, &query, timeout, view)? {
        if let Some(Term::NamedNode(f)) = &row[0]
            && let Some(found) = wanted.get_mut(&feature_number(f.as_str()))
        {
            found.push(f.as_str().to_owned());
        }
    }
    let mut out = serde_json::Map::new();
    for (n, mut iris) in wanted {
        if !iris.is_empty() {
            iris.sort_unstable();
            out.insert(n.to_string(), iris.into());
        }
    }
    Ok(serde_json::Value::Object(out))
}

#[cfg(test)]
mod tests {
    /// The text of a date is no neighbour of an infinite number.
    #[test]
    fn dates_and_infinite_numbers_share_no_range() {
        let of = |min: &str, max: &str| {
            serde_json::json!({"collection": min, "features": 1, "facets": [
                {"key": "k", "title": "K", "range": true, "min": min, "max": max, "count": 1}]})
        };
        let shared = |a, b| super::combine_facets(vec![a, b])["shared"].clone();
        let dates = || of("2024-01-01", "2024-02-01");
        assert_eq!(shared(dates(), of("INF", "INF")), serde_json::json!([]));
        assert_eq!(
            shared(dates(), of("2023-01-01", "2023-01-02"))[0]["min"],
            "2023-01-01"
        );
        assert_eq!(
            shared(of("-INF", "INF"), of("INF", "INF"))[0]["min"],
            "-INF"
        );
    }

    #[test]
    fn a_layer_past_the_limit_keeps_one_feature_per_cell() {
        // 300,000 points over a 512-unit square: 1.1 per unit.
        let centres: Vec<(f64, f64)> = (0..300_000)
            .map(|i| ((i % 600) as f64 * 0.85, (i / 600) as f64))
            .collect();
        let kept = thinned(&centres, 1.0);
        assert!(
            kept.len() <= MAX_FEATURES && kept.len() > MAX_FEATURES / 4,
            "{}",
            kept.len()
        );
        // The order stays, and they are spread over the whole square.
        assert!(kept.windows(2).all(|w| w[0] < w[1]));
        for (x0, y0) in [(0.0, 0.0), (256.0, 0.0), (0.0, 256.0), (256.0, 256.0)] {
            let n = kept
                .iter()
                .filter(|&&k| {
                    let (x, y) = centres[k];
                    (x0..x0 + 256.0).contains(&x) && (y0..y0 + 250.0).contains(&y)
                })
                .count();
            assert!(
                n > kept.len() / 5,
                "{n} of {} in the quarter at {x0} {y0}",
                kept.len()
            );
        }
        // Fewer than the limit come back as they are.
        assert_eq!(thinned(&centres[..10], 1.0), (0..10).collect::<Vec<_>>());
        // Lon/lat to Web Mercator and back.
        let (x, y) = mercator(4.35, 50.85);
        let (lon, lat) = lon_lat(x, y);
        assert!((lon - 4.35).abs() < 1e-9 && (lat - 50.85).abs() < 1e-9);
    }

    /// The tile at zoom `z` over the point `lon lat`.
    fn tile_of(z: u32, lon: f64, lat: f64) -> (u32, u32) {
        let n = f64::from(1u32 << z);
        let x = ((lon + 180.0) / 360.0 * n).floor() as u32;
        let lat = lat.to_radians();
        let y = ((1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * n)
            .floor() as u32;
        (x, y)
    }

    /// After a write that the facet index follows, the kept tiles away from what it changed
    /// stay for the new data, and those over the moved feature's old and new place are made
    /// again (#596); a change of the shapes keeps none.
    #[test]
    fn a_write_keeps_the_tiles_away_from_what_it_changed() {
        use super::{Arc, Duration, lock, warm};
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("tiles-carried");
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:a a ex:Station ; geo:hasGeometry ex:ga . ex:ga geo:asWKT \"POINT(4.4 50.8)\"^^geo:wktLiteral .\n\
                 ex:b a ex:Station ; geo:hasGeometry ex:gb . ex:gb geo:asWKT \"POINT(10.0 45.0)\"^^geo:wktLiteral .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        // A zoom that sends every feature with its IRI (#597).
        let z = MERGE_BELOW;
        let tile = |lon: f64, lat: f64| -> Vec<u8> {
            let (x, y) = tile_of(z, lon, lat);
            let r = ureq::get(&format!("{base}/kg/tiles/Station/{z}/{x}/{y}.mvt"))
                .call()
                .unwrap();
            assert_eq!(r.status(), 200);
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
            body
        };
        // Whether the tile over `lon lat` is kept for the data version `v`.
        let kept = |v, lon: f64, lat: f64| {
            let (x, y) = tile_of(z, lon, lat);
            lock(&entry.map.tiles.cache)
                .tiles
                .keys()
                .any(|k| k.2 == v && k.3 == "Station" && (k.4, k.5, k.6) == (z, x, y))
        };
        let shows = |body: &[u8], iri: &str| body.windows(iri.len()).any(|w| w == iri.as_bytes());
        let before = crate::ogc::data_version(&state, &entry).unwrap();
        assert!(shows(&tile(4.4, 50.8), "http://example.com/a"));
        assert!(shows(&tile(10.0, 45.0), "http://example.com/b"));
        assert!(kept(before, 4.4, 50.8) && kept(before, 10.0, 45.0));
        // Gzipped whole answers, kept for a body big enough to be worth it, here put in.
        for (lon, lat) in [(4.4, 50.8), (10.0, 45.0)] {
            let (x, y) = tile_of(z, lon, lat);
            let k = (
                entry.id,
                None,
                before,
                "\u{0}answer:Station?".to_owned(),
                z,
                x,
                y,
            );
            lock(&entry.map.tiles.cache).insert(k, Arc::new(b"zipped".to_vec()));
        }
        let write = |update: &str| {
            let r = ureq::post(&format!("{base}/kg/update"))
                .set("Authorization", "Bearer t")
                .set("Content-Type", "application/sparql-update")
                .send_string(update)
                .unwrap();
            assert_eq!(r.status(), 200);
        };
        // b moves from 10 45 to 2 48; a, far from both, is left alone.
        write(
            "PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
             DELETE { <http://example.com/gb> geo:asWKT ?w } \
             INSERT { <http://example.com/gb> geo:asWKT \"POINT(2.0 48.0)\"^^geo:wktLiteral } \
             WHERE { <http://example.com/gb> geo:asWKT ?w }",
        );
        // The warm-up's first step: the facet index brought up to date, the collections not
        // made again yet.
        let now = crate::ogc::data_version(&state, &entry).unwrap();
        assert_ne!(now, before);
        let (made_for, collections) = crate::ogc::kept_collections(&entry, Reader::Map).unwrap();
        assert_eq!(made_for, before);
        let mut warmed = super::Warmed {
            collections: 0,
            counted: 0,
            failed: Vec::new(),
            left: Vec::new(),
            graphs: 0,
            of_graphs: 0,
            indexed: 0,
            unindexed: Vec::new(),
            boxless: Vec::new(),
            updated: 0,
            carried: 0,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        super::update_indexes(&entry, &collections, now, deadline, None, &mut warmed);
        assert_eq!(
            (warmed.updated, warmed.carried),
            (1, 1),
            "{:?}",
            warmed.failed
        );
        assert!(kept(now, 4.4, 50.8), "the tile away from the write stays");
        assert!(!kept(now, 10.0, 45.0), "the tile b left is made again");
        // Its gzipped answer goes along.
        let answered = |v, lon: f64, lat: f64| {
            let (x, y) = tile_of(z, lon, lat);
            lock(&entry.map.tiles.cache)
                .tiles
                .keys()
                .any(|k| k.2 == v && k.3 == "\u{0}answer:Station?" && (k.4, k.5, k.6) == (z, x, y))
        };
        assert!(answered(now, 4.4, 50.8) && !answered(now, 10.0, 45.0));
        // The planted answers are not gzip: taken out before a request could be answered with
        // one. A tile request starts making the collections again on a thread, and once that
        // is done before the request reads them, the answer kept for `now` is used.
        lock(&entry.map.tiles.cache)
            .tiles
            .retain(|k, _| k.3 != "\u{0}answer:Station?");
        // Meanwhile, the kept tile answers: marked here, to tell it from one made again.
        {
            let (x, y) = tile_of(z, 4.4, 50.8);
            let mut cache = lock(&entry.map.tiles.cache);
            let k = (entry.id, None, now, "Station".to_owned(), z, x, y);
            cache.tiles.get_mut(&k).unwrap().0 = Arc::new(b"carried".to_vec());
        }
        assert_eq!(tile(4.4, 50.8), b"carried");
        {
            let (x, y) = tile_of(z, 4.4, 50.8);
            lock(&entry.map.tiles.cache)
                .tiles
                .retain(|k, _| (k.4, k.5, k.6) != (z, x, y) || k.2 != now);
        }
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        assert!(shows(&tile(4.4, 50.8), "http://example.com/a"));
        assert!(!shows(&tile(10.0, 45.0), "http://example.com/b"));
        assert!(shows(&tile(2.0, 48.0), "http://example.com/b"));
        // A write the index cannot follow (the schema) keeps none.
        write(
            "INSERT DATA { <http://example.com/Station> \
             <http://www.w3.org/2000/01/rdf-schema#subClassOf> <http://example.com/Place> }",
        );
        let warmed = warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let later = crate::ogc::data_version(&state, &entry).unwrap();
        assert_eq!(warmed.carried, 0);
        assert!(!kept(later, 4.4, 50.8));
    }

    /// After a write, a tile is drawn from the facet index before the write, not kept, until
    /// the index is brought up to date; then from that one, and kept for the data as it is
    /// (#870).
    #[test]
    fn after_a_write_tiles_are_drawn_from_the_last_index_until_the_new_one_is_made() {
        use super::{Arc, Duration, lock, warm};
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("tiles-last-index");
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:a a ex:Station ; geo:hasGeometry ex:ga . ex:ga geo:asWKT \"POINT(4.4 50.8)\"^^geo:wktLiteral .\n\
                 ex:b a ex:Station ; geo:hasGeometry ex:gb . ex:gb geo:asWKT \"POINT(10.0 45.0)\"^^geo:wktLiteral .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let z = MERGE_BELOW;
        let (x, y) = tile_of(z, 10.0, 45.0);
        // The tile over b, and whether it came with a tag.
        let tile = || -> (Vec<u8>, bool) {
            let r = ureq::get(&format!("{base}/kg/tiles/Station/{z}/{x}/{y}.mvt"))
                .call()
                .unwrap();
            assert_eq!(r.status(), 200);
            let tagged = r.header("ETag").is_some();
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
            (body, tagged)
        };
        let kept = |v| {
            lock(&entry.map.tiles.cache)
                .tiles
                .keys()
                .any(|k| k.2 == v && k.3 == "Station" && (k.4, k.5, k.6) == (z, x, y))
        };
        let b = "http://example.com/b";
        let shows = |body: &[u8]| body.windows(b.len()).any(|w| w == b.as_bytes());
        let before = crate::ogc::data_version(&state, &entry).unwrap();
        assert!(crate::facet_index::has(
            &entry,
            &View::default(),
            before,
            "Station"
        ));
        // As while the warm-up after a write makes the collections again: the kept ones answer.
        crate::ogc::set_rebuilding(&entry, Reader::Map, true);
        let r = ureq::post(&format!("{base}/kg/update"))
            .set("Authorization", "Bearer t")
            .set("Content-Type", "application/sparql-update")
            .send_string("DELETE WHERE { <http://example.com/b> ?p ?o }")
            .unwrap();
        assert_eq!(r.status(), 200);
        let now = crate::ogc::data_version(&state, &entry).unwrap();
        assert_ne!(now, before);
        // Drawn from the index before the write: b, which the write removed, is still there;
        // neither kept nor tagged. The request starts the warm-up that brings the index up to
        // date.
        let (body, tagged) = tile();
        assert!(shows(&body), "drawn from the last index");
        assert!(!tagged);
        assert!(!kept(now) && !kept(before));
        let up_to_date = |v| {
            for _ in 0..3000 {
                if crate::facet_index::has(&entry, &View::default(), v, "Station") {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("no index for {v:?}");
        };
        up_to_date(now);
        // Then the removed feature is gone, and the tile is kept for the data as it is, also
        // while the collections from before the write answer.
        let (body, _) = tile();
        assert!(!shows(&body), "drawn from the index of the data as it is");
        assert!(kept(now));
        crate::ogc::set_rebuilding(&entry, Reader::Map, false);
        // Once the warm-up the first tile started has ended: one still running would leave
        // the next tile none to start, and nothing would bring the index up to date.
        drop(loop {
            if let Some(slot) = super::warm_slot(&entry) {
                break slot;
            }
            std::thread::sleep(Duration::from_millis(10));
        });
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let (body, tagged) = tile();
        assert!(!shows(&body) && tagged);
        // Collections made again at once, before the index: the last index draws too.
        let r = ureq::post(&format!("{base}/kg/update"))
            .set("Authorization", "Bearer t")
            .set("Content-Type", "application/sparql-update")
            .send_string(
                "PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
                 INSERT DATA { <http://example.com/b> a <http://example.com/Station> ; \
                 geo:hasGeometry <http://example.com/gb> . <http://example.com/gb> geo:asWKT \
                 \"POINT(10.0 45.0)\"^^geo:wktLiteral }",
            )
            .unwrap();
        assert_eq!(r.status(), 200);
        let later = crate::ogc::data_version(&state, &entry).unwrap();
        let (_, made_for) = crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        assert_eq!(made_for, Some(later));
        let (body, tagged) = tile();
        assert!(!shows(&body) && !tagged, "drawn from the last index");
        assert!(!kept(later));
        up_to_date(later);
        let (body, _) = tile();
        assert!(
            shows(&body),
            "the added feature, once the index is up to date"
        );
        assert!(kept(later));
    }

    /// After a start, the warm-up makes the facet indexes of the collections drawn at the
    /// lowest zooms before it counts facets, and the others after, lowest zoom first (#870).
    #[test]
    fn the_warm_up_indexes_what_the_lowest_zooms_draw_first() {
        use super::{Arc, Duration, WARM_STEPS, lock, warm};
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("tiles-first-zooms");
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:a a ex:Apple ; geo:hasGeometry ex:ga . ex:ga geo:asWKT \"POINT(4.4 50.8)\"^^geo:wktLiteral .\n\
                 ex:m a ex:Mango ; geo:hasGeometry ex:gm . ex:gm geo:asWKT \"POINT(4.5 50.8)\"^^geo:wktLiteral .\n\
                 ex:z a ex:Zebra ; geo:hasGeometry ex:gz . ex:gz geo:asWKT \"POINT(10.0 45.0)\"^^geo:wktLiteral .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        // Apples from zoom 12 on, mangos from zoom 9, zebras at every zoom.
        let shapes = |method: &str, path: &str| {
            ureq::request(method, &format!("{base}/$/datasets/kg/shapes{path}"))
                .set("Authorization", "Bearer t")
        };
        shapes("POST", "/customise").call().unwrap();
        for (class, zoom) in [("Apple", 12), ("Mango", 9)] {
            let file = shapes("GET", &format!("/files/{class}.ttl"))
                .call()
                .unwrap()
                .into_string()
                .unwrap();
            let edited = file.replacen(
                "tts:color",
                &format!("tts:minZoom {zoom} ;\n    tts:color"),
                1,
            );
            assert_ne!(edited, file);
            shapes("PUT", &format!("/files/{class}.ttl"))
                .send_string(&edited)
                .unwrap();
        }
        // Once no other warm-up of it runs (the server's own after its start, say).
        let _slot = loop {
            if let Some(slot) = super::warm_slot(&entry) {
                break slot;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        lock(&WARM_STEPS).remove(&entry.id);
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let steps = lock(&WARM_STEPS).remove(&entry.id).unwrap_or_default();
        assert_eq!(steps, ["Zebra", "(counts)", "Mango", "Apple"]);
    }

    #[test]
    fn one_warm_up_of_a_dataset_at_a_time() {
        let entry = |name: &str| {
            crate::admin::Entry::new(
                name.to_owned(),
                tripletrail::Engine::new_tripletrail(),
                None,
                crate::admin::Mode::ReadWrite,
            )
        };
        let (one, two) = (entry("one"), entry("two"));
        let slot = super::warm_slot(&one).expect("free");
        assert!(super::warm_slot(&one).is_none(), "taken twice");
        assert!(
            super::warm_slot(&one).is_none(),
            "a refusal gave the slot back"
        );
        let other = super::warm_slot(&two).expect("another dataset");
        drop(slot);
        assert!(super::warm_slot(&one).is_some(), "not given back");
        drop(other);
    }

    use super::*;

    #[test]
    fn a_feature_number_is_40_bits_of_fnv_1a() {
        // FNV-1a 64 of the empty string and of "a", the published test values, cut to 40 bits.
        assert_eq!(feature_number(""), 0xcbf2_9ce4_8422_2325 & 0xff_ffff_ffff);
        assert_eq!(feature_number("a"), 0xaf63_dc4c_8601_ec8c & 0xff_ffff_ffff);
        // map.js's `featureNumber` gives the same (checked in tests/ui.rs).
        assert_eq!(
            feature_number("http://data.europa.eu/949/tunnel/0fc55bc6a3"),
            154_522_281_420
        );
    }

    /// The facet filters of a tile request are kept for the next tiles of the same query
    /// (#871), and made again for another query, other collections, or a filter that reads
    /// the tile or the data.
    #[test]
    fn tiles_of_one_query_share_its_facet_filters() {
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:a a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.4 50.8)\"^^geo:wktLiteral ] .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let get = |path: &str| {
            let r = ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap();
            assert_eq!(r.status(), 200, "{path}");
        };
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let kept = || {
            lock(&entry.map.tiles.filters)
                .iter()
                .map(|k| (k.query.clone(), Arc::as_ptr(&k.filters)))
                .collect::<Vec<_>>()
        };
        get("all/3/4/2.mvt?collection=Station");
        let first = kept();
        assert_eq!(first.len(), 1);
        // Another tile of the query, at the same zoom: the same filters.
        get("all/3/4/3.mvt?collection=Station");
        assert_eq!(kept(), first);
        // Another query: its own.
        get("all/3/4/2.mvt?collection=Station&datetime=2020-01-01/..");
        assert_eq!(kept().len(), 2);
        // A box reads the store's indexes: not kept.
        get("all/3/4/2.mvt?collection=Station&bbox=4,50,5,51");
        assert_eq!(kept().len(), 2);
        // Dropped with the other tile caches.
        entry.map.tiles.clear();
        assert!(kept().is_empty());
    }

    /// Deleting a dataset frees its map caches with it (#584): they are its entry's, not a
    /// process-wide map that a delete must remember to clear.
    #[test]
    /// Deleting a dataset frees its map caches (#584): kept tiles, facet indexes and feature
    /// lists, which another dataset's requests leave alone.
    fn deleting_a_dataset_frees_its_tile_caches() {
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:a a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.4 50.8)\"^^geo:wktLiteral ] .\n\
                 ex:b a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.9)\"^^geo:wktLiteral ] .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![
                ("kg".to_owned(), engine),
                ("other".to_owned(), Engine::new_tripletrail()),
            ],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let r = ureq::get(&format!("{base}/kg/tiles/all/3/4/2.mvt"))
            .call()
            .unwrap();
        assert_eq!(r.status(), 200);
        let r = ureq::get(&format!("{base}/kg/tiles/features?collection=Station"))
            .call()
            .unwrap();
        assert_eq!(r.status(), 200);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let other = Arc::clone(&state.registry.read().unwrap().datasets["other"]);
        assert!(entry.map.tiles.bytes() > 0, "a tile kept");
        let tile = lock(&entry.map.tiles.cache)
            .tiles
            .values()
            .map(|(t, _)| Arc::downgrade(t))
            .next()
            .unwrap();
        let list = entry.map.features.any().expect("a feature list kept");
        // The warm-up makes the collection's facet index.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let index = loop {
            if let Some(index) = entry.map.facets.any() {
                break index;
            }
            assert!(std::time::Instant::now() < deadline, "no facet index made");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(other.map.facets.bytes() + other.map.features.bytes(), 0);
        drop(other);
        let kept = Arc::downgrade(&entry);
        drop(entry);
        let r = ureq::delete(&format!("{base}/$/datasets/kg"))
            .set("Authorization", "Bearer t")
            .call()
            .unwrap();
        assert_eq!(r.status(), 200);
        // Once the requests that held the entry are over.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while kept.upgrade().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the entry is still held"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(tile.upgrade().is_none(), "the tile outlived its dataset");
        assert!(
            list.upgrade().is_none(),
            "the feature list outlived its dataset"
        );
        assert!(
            index.upgrade().is_none(),
            "the facet index outlived its dataset"
        );
    }

    /// A collection's facet index is made once (#628) when measured requests and the warm-up
    /// all find none: the request that comes first makes it, and the others wait for it.
    #[test]
    fn a_measured_request_and_the_warm_up_make_the_index_once() {
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:a a ex:Line ; ex:kind \"x\" ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.4 50.8, 4.5 50.9)\"^^geo:wktLiteral ] .\n\
                 ex:b a ex:Line ; ex:kind \"y\" ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.5 50.9, 4.6 50.9)\"^^geo:wktLiteral ] .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 4,
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let (collections, _) = crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        let id = collections[0].id.clone();
        // Each build long enough for the others to come while it runs.
        crate::facet_index::SLOW
            .lock()
            .unwrap()
            .insert(entry.id, Duration::from_millis(1500));
        let measured = || {
            let url = format!("{base}/kg/tiles/facets/{id}?measure=length");
            std::thread::spawn(move || {
                let r = ureq::get(&url).call().unwrap();
                assert_eq!(r.status(), 200);
                r.into_string().unwrap()
            })
        };
        let first = measured();
        std::thread::sleep(Duration::from_millis(300));
        let second = measured();
        let warmed = warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let (first, second) = (first.join().unwrap(), second.join().unwrap());
        crate::facet_index::SLOW.lock().unwrap().remove(&entry.id);
        let made = crate::facet_index::MADE.lock().unwrap()[&entry.id];
        assert_eq!(made, 1, "builds of the index");
        assert_eq!(warmed.failed, Vec::<String>::new());
        // Both answered from that index, with lengths.
        assert_eq!(first, second);
        assert!(first.contains("\"km\":"), "{first}");
        assert!(!first.contains("\"km\":null"), "{first}");
    }

    /// The facet indexes of a dataset are made one at a time (#771): measured facet requests
    /// for three collections at once, on a cold dataset, each wait for the build before.
    #[test]
    fn the_facet_indexes_of_a_dataset_are_made_one_at_a_time() {
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:a a ex:Line ; ex:kind \"x\" ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.4 50.8, 4.5 50.9)\"^^geo:wktLiteral ] .\n\
                 ex:s a ex:Station ; ex:kind \"y\" ; geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.9)\"^^geo:wktLiteral ] .\n\
                 ex:d a ex:Depot ; ex:kind \"z\" ; geo:hasGeometry [ geo:asWKT \"POINT(4.6 50.9)\"^^geo:wktLiteral ] .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 6,
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let (collections, _) = crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        assert_eq!(collections.len(), 3);
        // Each build long enough for the others to come while it runs.
        crate::facet_index::SLOW
            .lock()
            .unwrap()
            .insert(entry.id, Duration::from_millis(400));
        let asked: Vec<_> = collections
            .iter()
            .map(|c| {
                let url = format!("{base}/kg/tiles/facets/{}?measure=length", c.id);
                std::thread::spawn(move || ureq::get(&url).call().unwrap().into_string().unwrap())
            })
            .collect();
        for answer in asked {
            let answer = answer.join().unwrap();
            assert!(answer.contains("\"km\":"), "{answer}");
        }
        crate::facet_index::SLOW.lock().unwrap().remove(&entry.id);
        let made = crate::facet_index::MADE.lock().unwrap()[&entry.id];
        assert_eq!(made, 3, "builds of the indexes");
        let builds = &entry.map.facets.builds;
        assert_eq!(
            builds.1.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "at once"
        );
        assert_eq!(
            builds.0.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "running"
        );
    }

    /// The kept measured facet answers count in the map's bytes (#627), and a measured answer
    /// of a newer data version takes the place of the older one's.
    #[test]
    fn measured_facets_count_in_the_bytes() {
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:a a ex:Line ; ex:kind \"x\" ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.4 50.8, 4.5 50.9)\"^^geo:wktLiteral ] .\n\
                 ex:b a ex:Line ; ex:kind \"y\" ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.5 50.9, 4.6 50.9)\"^^geo:wktLiteral ] .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let (collections, _) = crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        let id = collections[0].id.clone();
        let measured = |entry: &Entry| {
            let r = ureq::get(&format!("{base}/kg/tiles/facets/{id}?measure=length"))
                .call()
                .unwrap();
            assert_eq!(r.status(), 200);
            lock(&entry.map.tiles.measured)
                .keys()
                .map(|k| k.2)
                .collect::<Vec<_>>()
        };
        let before = entry.map.tiles.bytes();
        let first = measured(&entry);
        assert_eq!(first.len(), 1, "{first:?}");
        let with_one = entry.map.tiles.bytes();
        assert!(with_one > before, "{with_one} > {before}");
        let r = ureq::post(&format!("{base}/kg/update"))
            .set("Authorization", "Bearer t")
            .send_form(&[(
                "update",
                "INSERT DATA { <http://example.com/c> <http://example.com/kind> \"z\" }",
            )])
            .unwrap();
        assert!(r.status() < 300);
        // Answered for the data before the write until the map is warmed again (#438).
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let second = measured(&entry);
        assert_eq!(second.len(), 1, "{second:?}");
        assert_ne!(second, first, "a newer data version");
        // The measured answers are what the bytes count of them.
        let all = entry.map.tiles.bytes();
        lock(&entry.map.tiles.measured).clear();
        assert!(
            entry.map.tiles.bytes() < all,
            "measured answers not counted"
        );
    }

    #[test]
    fn layers_drawn_in_parallel_come_back_in_their_order() {
        // Few features: drawn here, in order.
        let here = std::thread::current().id();
        let small = drawn_in_parallel(
            &[1, 2, 3],
            |_| 10,
            |n| (*n * 2, std::thread::current().id()),
        );
        assert_eq!(small.iter().map(|d| d.0).collect::<Vec<_>>(), [2, 4, 6]);
        assert!(small.iter().all(|d| d.1 == here));
        // Many: each layer once, in the layers' order whichever thread drew it.
        let layers: Vec<usize> = (0..31).collect();
        let drawn = drawn_in_parallel(
            &layers,
            |n| DRAWN_IN_PARALLEL / 10 * (n % 4),
            |n| {
                std::thread::sleep(Duration::from_millis(2));
                *n * 3
            },
        );
        assert_eq!(drawn, layers.iter().map(|n| n * 3).collect::<Vec<_>>());
        // One layer, however large, is drawn here.
        let one = drawn_in_parallel(&[7], |_| usize::MAX / 2, |_| std::thread::current().id());
        assert_eq!(one, [here]);
    }

    #[test]
    fn the_cache_is_capped_in_bytes() {
        let key = |n: u32| (1, None, (1, None), "layer".to_owned(), 0, n, 0);
        // Each 30-byte tile costs 30 + 2 × 5 (its layer name, held twice) + KEY_BYTES.
        let each = 40 + KEY_BYTES;
        let mut cache = TileCache::new(3 * each + 10, each + 10);
        for n in 0..3 {
            cache.insert(key(n), Arc::new(vec![0; 30]));
        }
        assert_eq!(cache.bytes, 3 * each);
        // The fourth pushes out the oldest.
        cache.insert(key(3), Arc::new(vec![0; 30]));
        assert_eq!(cache.bytes, 3 * each);
        assert!(cache.get(&key(0)).is_none());
        assert!(cache.get(&key(1)).is_some() && cache.get(&key(3)).is_some());
        // A tile over the per-tile cap is not kept.
        cache.insert(key(4), Arc::new(vec![0; 41]));
        assert!(cache.get(&key(4)).is_none());
        assert_eq!(cache.bytes, 3 * each);
        // Empty tiles with long (filtered) layer names count too, and push out others.
        let long = |n: u32| (1, None, (1, None), "x".repeat(20), 1, n, 0);
        for n in 0..3 {
            cache.insert(long(n), Arc::new(Vec::new()));
        }
        assert!(cache.get(&key(3)).is_none());
        assert_eq!(cache.bytes, 3 * each);
    }

    #[test]
    fn the_cache_keeps_the_tiles_used_last() {
        let key = |n: u32| (1, None, (1, None), "layer".to_owned(), 0, n, 0);
        let each = 40 + KEY_BYTES;
        let mut cache = TileCache::new(3 * each + 10, each + 10);
        for n in 0..3 {
            cache.insert(key(n), Arc::new(vec![0; 30]));
        }
        // The first, used again, outlives the second (#595).
        assert!(cache.get(&key(0)).is_some());
        cache.insert(key(3), Arc::new(vec![0; 30]));
        assert!(cache.get(&key(1)).is_none());
        assert!(cache.get(&key(0)).is_some() && cache.get(&key(2)).is_some());
        // A tile asked for again and again does not grow the order without end.
        for _ in 0..10_000 {
            cache.get(&key(0));
        }
        assert!(cache.order.len() <= 2 * cache.tiles.len() + 1024 + 1);
        cache.insert(key(4), Arc::new(vec![0; 30]));
        assert!(cache.get(&key(0)).is_some() && cache.get(&key(3)).is_none());
    }

    #[test]
    fn a_tag_matches_weakly_or_any() {
        let tag = "W/\"00ff\"";
        assert!(matches_tag("W/\"00ff\"", tag));
        assert!(matches_tag("\"00ff\"", tag));
        assert!(matches_tag("\"aa\", W/\"00ff\"", tag));
        assert!(matches_tag("*", tag));
        assert!(!matches_tag("W/\"00fe\"", tag));
    }

    #[test]
    fn tile_bounds() {
        let (minx, miny, maxx, maxy) = bounds(0, 0, 0, 0.0);
        assert_eq!((minx, miny, maxx, maxy), (-HALF, -HALF, HALF, HALF));
        let (minx, _, _, maxy) = bounds(1, 1, 0, 0.0);
        assert_eq!((minx, maxy), (0.0, HALF));
        let (lon, lat) = lon_lat(HALF, HALF);
        assert_eq!(lon, 180.0);
        assert!((lat - 85.051_128_78).abs() < 1e-6);
    }

    /// The facet index's feature table holds, for each feature of a collection, the geometry its
    /// tiles draw (#598): of the first alternative with one, the most detailed, points
    /// included, after `tts:mostSpecificOnly`. A collection with a geometry outside CRS84 has
    /// no table (its tiles keep the query).
    #[test]
    fn the_feature_table_holds_what_a_tile_draws() {
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("tiles-drawn");
        let line = |x: f64, n: usize| {
            let points: Vec<String> = (0..n)
                .map(|i| format!("{} {}", x + i as f64 * 0.01, 50.0 + i as f64 * 0.01))
                .collect();
            format!("\"LINESTRING({})\"^^geo:wktLiteral", points.join(", "))
        };
        let ttl = format!(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             ex:sec1 ex:own [ geo:asWKT {sec1} ] .\n\
             ex:sec2 ex:own [ geo:asWKT {sec2} ] .\n\
             ex:t1 a ex:Element, ex:Track ; ex:own [ geo:asWKT {t1} ] ; ex:partOf ex:sec1 .\n\
             ex:t2 a ex:Element, ex:Track ; ex:partOf ex:sec2 .\n\
             ex:t3 a ex:Element, ex:Track ; ex:own [ geo:asWKT {t3a} ], [ geo:asWKT {t3b} ] .\n\
             ex:t4 a ex:Element, ex:Track ; ex:own [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n\
             ex:t5 a ex:Element, ex:Track ; ex:partOf ex:sec1, ex:sec2 .\n\
             ex:e1 a ex:Element ; ex:own [ geo:asWKT \"POINT(5 51)\"^^geo:wktLiteral ] ; ex:partOf ex:sec1 .\n\
             ex:e2 a ex:Element .\n\
             ex:s1 a ex:Site ; ex:own [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)\"^^geo:wktLiteral ] .\n\
             ex:s2 a ex:Site ; ex:own [ geo:asWKT \"POINT(3.72 51.05)\"^^geo:wktLiteral ] .\n",
            sec1 = line(4.0, 2),
            sec2 = line(4.1, 5),
            t1 = line(4.2, 2),
            t3a = line(4.3, 2),
            t3b = line(4.3, 3),
        );
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let shapes = "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             ex:Track rdfs:subClassOf ex:Element .\n\
             <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map ; tts:mostSpecificOnly true .\n\
             <urn:my:element> a sh:NodeShape ; sh:targetClass ex:Element ; tts:key \"element\" ;\n\
               tts:geometry [ sh:path [ sh:alternativePath ( ( ex:own geo:asWKT ) ( ex:partOf ex:own geo:asWKT ) ) ] ] .\n\
             <urn:my:track> a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
               tts:geometry [ sh:path [ sh:alternativePath ( ( ex:own geo:asWKT ) ( ex:partOf ex:own geo:asWKT ) ) ] ] .\n\
             <urn:my:site> a sh:NodeShape ; sh:targetClass ex:Site ; tts:key \"site\" ;\n\
               tts:geometry [ sh:path ( ex:own geo:asWKT ) ] .\n";
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(shapes)
            .unwrap();
        assert_eq!(r.status(), 200);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        check(&state, &entry, (5, 4.1));
        // A write: t2 gets a point of its own, which the table brought up to date from the one
        // before it (#508) draws instead of its section's line.
        let r = ureq::post(&format!("{base}/kg/update"))
            .set("Authorization", "Bearer t")
            .set("Content-Type", "application/sparql-update")
            .send_string(
                "INSERT DATA { <http://example.com/t2> <http://example.com/own> <http://example.com/g2> . \
                 <http://example.com/g2> <http://www.opengis.net/ont/geosparql#asWKT> \
                 \"POINT(4.6 50.6)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> }",
            )
            .unwrap();
        assert_eq!(r.status(), 200);
        let warmed = warm(&state, &entry, Duration::from_secs(60)).unwrap();
        assert!(warmed.updated > 0, "brought up to date");
        check(&state, &entry, (1, 4.6));
    }

    /// An unfiltered tile of a warmed dataset is drawn from the facet index with no query
    /// (#599), and has the bytes its query gave; a feature with two lines on the same
    /// alternative (t5, on two sections) is drawn in the tiles of each, with the one there.
    #[test]
    fn an_unfiltered_tile_is_drawn_from_the_index_with_no_query() {
        use std::sync::atomic::Ordering;
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("tiles-from-index");
        let line = |x: f64, n: usize| {
            let points: Vec<String> = (0..n)
                .map(|i| format!("{} {}", x + i as f64 * 0.01, 50.0 + i as f64 * 0.01))
                .collect();
            format!("\"LINESTRING({})\"^^geo:wktLiteral", points.join(", "))
        };
        let ttl = format!(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             ex:sec1 ex:own [ geo:asWKT {sec1} ] .\n\
             ex:sec2 ex:own [ geo:asWKT {sec2} ] .\n\
             ex:t1 a ex:Track ; ex:own [ geo:asWKT {t1} ] ; ex:partOf ex:sec1 .\n\
             ex:t2 a ex:Track ; ex:partOf ex:sec2 .\n\
             ex:t3 a ex:Track ; ex:own [ geo:asWKT {t3a} ], [ geo:asWKT {t3b} ] .\n\
             ex:t4 a ex:Track ; ex:own [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n\
             ex:t5 a ex:Track ; ex:partOf ex:sec1, ex:sec2 .\n\
             ex:t6 a ex:Track ; ex:own [ geo:asWKT \"POINT(4.32 50.3)\"^^geo:wktLiteral ] ; ex:partOf ex:sec1 .\n\
             ex:s1 a ex:Site ; ex:own [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)\"^^geo:wktLiteral ] .\n",
            sec1 = line(4.0, 2),
            sec2 = line(4.1, 5),
            t1 = line(4.2, 2),
            t3a = line(4.3, 2),
            t3b = line(4.3, 3),
        );
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let shapes = "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .\n\
             <urn:my:track> a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
               tts:geometry [ sh:path [ sh:alternativePath ( ( ex:own geo:asWKT ) ( ex:partOf ex:own geo:asWKT ) ) ] ] .\n\
             <urn:my:site> a sh:NodeShape ; sh:targetClass ex:Site ; tts:key \"site\" ;\n\
               tts:geometry [ sh:path ( ex:own geo:asWKT ) ] .\n";
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(shapes)
            .unwrap();
        assert_eq!(r.status(), 200);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        // The tiles of each vertex, at several zooms.
        let tile_of = |lon: f64, lat: f64, z: u32| {
            let n = f64::from(1u32 << z);
            let x = ((lon + 180.0) / 360.0 * n).floor() as u32;
            let r = lat.to_radians();
            let y = ((1.0 - (r.tan() + 1.0 / r.cos()).ln() / std::f64::consts::PI) / 2.0 * n)
                .floor() as u32;
            (z, x, y)
        };
        let mut tiles: Vec<(u32, u32, u32)> = Vec::new();
        for (lon, lat) in [
            (4.0, 50.0),
            (4.1, 50.0),
            (4.14, 50.04),
            (4.2, 50.0),
            (4.3, 50.0),
            (4.32, 50.3),
            (4.5, 50.5),
        ] {
            for z in [0, 5, 9, 12, 15] {
                tiles.push(tile_of(lon, lat, z));
            }
        }
        tiles.sort_unstable();
        tiles.dedup();
        let get = |path: &str| {
            let r = ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap();
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
            body
        };
        let queries = || entry.stats.own_queries.load(Ordering::Relaxed);
        // Before the warm-up has made the index, a tile is read with its query.
        let (z, x, y) = tiles[tiles.len() - 1];
        let before = queries();
        let early = get(&format!("track/{z}/{x}/{y}.mvt"));
        assert!(queries() > before, "no index yet: the query");
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        // No warm-up in the background while the queries are counted.
        let _slot = warm_slot(&entry).expect("no warm-up runs");
        let (collections, version) =
            crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        let version = version.expect("a data version");
        let view = View::default();
        let track = collections.iter().find(|c| c.id == "track").unwrap();
        let index = crate::facet_index::of(&entry, &view, version, "track").unwrap();
        assert!(index.draws());
        let mut sec1_only = false;
        for &(z, x, y) in &tiles {
            let positions = index.near(&tile_rect(z, x, y), MAX_FEATURES).unwrap();
            let drawn = index_tile(
                track,
                &index,
                &positions,
                None,
                None,
                z,
                x,
                y,
                &Budget::unlimited(),
            )
            .unwrap()
            .expect("a window test");
            let queried = group_tiles(
                &entry,
                &[track],
                None,
                "",
                None,
                &[],
                z,
                x,
                y,
                None,
                &view,
                &Budget::unlimited(),
            )
            .unwrap()
            .remove(0)
            .1;
            assert_eq!(drawn, queried, "track {z}/{x}/{y}");
            if (z, x, y) == tiles[tiles.len() - 1] {
                assert_eq!(drawn, early, "the same bytes before the index");
            }
            let holds = |f: &str| drawn.windows(f.len()).any(|w| w == f.as_bytes());
            // The tile of sec1's line, without sec2's: t5 is drawn there too, with sec1's line.
            if (z, x, y) == tile_of(4.0, 50.0, 12) {
                assert!(!holds("example.com/t2"), "sec2 is not in {z}/{x}/{y}");
                assert!(holds("example.com/t5"), "t5 in {z}/{x}/{y}");
                sec1_only = true;
            }
        }
        assert!(sec1_only, "a tile of sec1 alone");
        // Unfiltered tiles over HTTP run no query.
        let before = queries();
        for &(z, x, y) in &tiles {
            get(&format!("all/{z}/{x}/{y}.mvt?collection=track"));
        }
        assert_eq!(queries(), before, "an unfiltered tile ran a query");
        // A collection whose geometry is outside CRS84 has no table: its query.
        let site = crate::facet_index::of(&entry, &view, version, "site").unwrap();
        assert!(!site.draws());
        get("site/0/0/0.mvt");
        let after = queries();
        assert!(after > before, "site: the query");
        // A limited caller has no index of its own: the query (leaks.rs checks its tiles).
        let limited = View {
            graphs: Some(Default::default()),
            ..View::default()
        };
        assert!(crate::facet_index::of(&entry, &limited, version, "track").is_none());
    }

    /// The values of a feature as one text (#2369).
    #[test]
    fn values_together_are_one_text() {
        use super::{MAX_COMBINATION, MIXED, combination, values_in};
        use tripletrail::oxigraph::model::{Literal, NamedNode, Term};
        let text = |s: &str| Term::from(Literal::from(s));
        assert_eq!(combination(&[]), None);
        assert_eq!(combination(&[text("a")]).unwrap(), "\u{1f}a\u{1f}");
        let iri = Term::from(NamedNode::new("http://example.com/x").unwrap());
        let decimal = Term::from(Literal::from(160.0));
        let all = [text("b|c"), iri, text("160"), decimal, text("b|c")];
        let together = combination(&all).unwrap();
        assert_eq!(
            together,
            "\u{1f}160\u{1f}b|c\u{1f}http://example.com/x\u{1f}"
        );
        assert_eq!(values_in(&together)[1]["value"], "b|c");
        // The separator in a value, also in the only one.
        assert_eq!(combination(&[text("a\u{1f}b")]).unwrap(), MIXED);
        assert!(values_in(MIXED).is_null());
        // Up to the bound, separators included, and one byte over it.
        let full = "x".repeat(MAX_COMBINATION - 4);
        let kept = combination(&[text(&full), text("y")]).unwrap();
        assert_eq!(kept.len(), MAX_COMBINATION);
        assert_eq!(combination(&[text(&full), text("yz")]).unwrap(), MIXED);
    }

    /// The queries a map request runs at once share its query memory (#771).
    #[test]
    fn the_queries_of_a_request_share_its_query_memory() {
        let view = View {
            query_memory: Some(1000),
            ..View::default()
        };
        assert_eq!(view.share(1).query_memory, Some(1000));
        assert_eq!(view.share(4).query_memory, Some(250));
        assert_eq!(view.share(5000).query_memory, Some(1));
        assert_eq!(View::default().share(4).query_memory, None);
    }

    /// A filtered, coloured or `prop.` tile of a warmed dataset is drawn from the facet index
    /// with no query (#600), with the bytes its query gave; a text facet keeps the query, and
    /// a text filter (`q`) runs one query, its search, before the index draws it (#771).
    #[test]
    fn a_filtered_or_coloured_tile_is_drawn_from_the_index_with_no_query() {
        use std::sync::atomic::Ordering;
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("tiles-filtered-from-index");
        let line = |i: usize| {
            let x = 4.30 + i as f64 * 0.003;
            format!(
                "\"LINESTRING({x} 50.80, {} 50.81)\"^^geo:wktLiteral",
                x + 0.002
            )
        };
        // Two gauges and two speeds, one of each, none, a decimal, a gauge as text, a speed
        // that is no number and one its datatype does not parse, and the same speed twice in two
        // forms. Codes for the combinations (#2369): a number in two forms, text with a `|`, with
        // the separator itself, and too long together.
        let long = |c: &str| c.repeat(1100);
        let long = format!(
            "ex:speed 140 , 140.0 ; ex:code \"{}\" , \"{}\"",
            long("a"),
            long("b")
        );
        let tracks = [
            "ex:gauge ex:standard , ex:broad ; ex:speed 80 , 120 ; ex:note \"Old line\" ; \
             <http://www.w3.org/2000/01/rdf-schema#label> \"Old line\"",
            "ex:gauge ex:standard ; ex:speed 160 ; ex:code 160 , 160.0 , \"160\" , \"b|c\" , \"a\"",
            "ex:note \"new\" ; <http://www.w3.org/2000/01/rdf-schema#label> \"New line\"",
            "ex:gauge ex:standard ; ex:speed 95.5 ; ex:code \"a\" , \"x\\u001Fy\"",
            "ex:gauge \"metre\" ; ex:speed 100 ; ex:code \"b|c\"",
            "ex:gauge ex:broad ; ex:speed \"fast\" , \"2e2\"^^<http://www.w3.org/2001/XMLSchema#integer>",
            long.as_str(),
        ];
        let mut ttl = String::from(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
        );
        for (i, t) in tracks.iter().enumerate() {
            ttl += &format!(
                "ex:t{i} a ex:Track ; {t} ; geo:hasGeometry [ geo:asWKT {} ] .\n",
                line(i)
            );
        }
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        // Named graphs for `graph=` (#868): t2 in both, t1 only as an object, others in none.
        engine
            .load(
                RdfFormat::TriG,
                "@prefix ex: <http://example.com/> .\n\
                 ex:g1 { ex:t0 ex:source \"a\" . ex:t2 ex:source \"a\" . ex:t4 ex:source \"a\" . \
                 ex:t5 ex:source \"a\" . ex:x ex:near ex:t1 . }\n\
                 ex:g2 { ex:t2 ex:source \"b\" . ex:t3 ex:source \"b\" . ex:t6 ex:source \"b\" . }\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let shapes = "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"Track\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
               sh:property [ sh:path ex:gauge ; tts:key \"gauge\" ; tts:facet tts:Facet-Values ] ,\n\
                 [ sh:path ex:speed ; tts:key \"speed\" ; tts:facet tts:Facet-Range ] ,\n\
                 [ sh:path ex:code ; tts:key \"code\" ; tts:facet tts:Facet-Values ] ,\n\
                 [ sh:path ex:note ; tts:key \"note\" ; tts:facet tts:Facet-Text ] .\n";
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Track.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(shapes)
            .unwrap();
        assert_eq!(r.status(), 200);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let _slot = warm_slot(&entry).expect("no warm-up runs");
        let (collections, version) =
            crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        let version = version.expect("a data version");
        let view = View::default();
        let track = collections.iter().find(|c| c.id == "Track").unwrap();
        let index = crate::facet_index::of(&entry, &view, version, "Track").unwrap();
        let tiles = [(0, 0, 0), (10, 524, 343), (14, 8388, 5499)];
        let cases = [
            "color.Track=speed",
            "color.Track=code&combinations=true",
            "color.Track=speed&prop.Track=gauge&prop.Track=code&combinations=true",
            "color.Track=code",
            "color.Track=gauge&prop.Track=speed",
            "prop.Track=gauge&prop.Track=speed",
            "Track.gauge=http://example.com/standard",
            "Track.gauge=metre&Track.gauge=http://example.com/broad&color.Track=speed",
            "Track.speed.min=100",
            "Track.speed.min=90&Track.speed.max=130&color.Track=gauge",
            "Track.speed.max=100&Track.speed.missing=true",
            "Track.gauge.missing=true",
            "Track.speed.missing=true&prop.Track=gauge",
            "Track.gauge=nothing",
            // A text filter (#771): alone, with a facet, coloured, and matching nothing.
            "q=old",
            "q=LINE",
            "q=ne&Track.speed.missing=true",
            "q=old&color.Track=speed&prop.Track=gauge",
            "q=nothing",
            // Graphs and boxes (#868): alone, together, with facets, a text and a colour.
            "graph=http://example.com/g1",
            "graph=http://example.com/g2&graph=http://example.com/g1&color.Track=speed",
            "graph=http://example.com/g2&Track.gauge=http://example.com/standard&prop.Track=speed",
            "graph=http://example.com/none",
            "graph=http://example.com/g1&q=line",
            "bbox=4.30,50.80,4.309,50.815",
            "bbox=4.3005,50.80,4.3125,50.8051&graph=http://example.com/g1&color.Track=gauge",
            "bbox=0,0,1,1",
        ];
        let has_q = |q: &str| q.split('&').any(|kv| kv.starts_with("q="));
        let params_of = |q: &str| {
            crate::Params(
                q.split('&')
                    .map(|kv| {
                        let (k, v) = kv.split_once('=').unwrap();
                        (k.to_owned(), v.to_owned())
                    })
                    .collect(),
            )
        };
        let mut drawn_any = 0;
        for q in cases {
            let params = params_of(q);
            for &(z, x, y) in &tiles {
                let window = tile_window(z, x, y);
                let scope = scope_filter(
                    &entry,
                    &view,
                    track,
                    &collections,
                    Some(&window),
                    &params,
                    false,
                    None,
                )
                .unwrap();
                let filter = facet_filter(track, &params, false, None, &scope).unwrap();
                assert!(filter.answered_by(&index), "{q}");
                assert_eq!(filter.search.is_some(), has_q(q), "{q}");
                let among = filter.search.as_ref().map(|p| {
                    let budget = Budget::unlimited();
                    text_matches(&entry, p, None, &view, &budget, "Track", (z, x, y))
                        .unwrap()
                        .0
                });
                if q == "q=old" {
                    // t0's note, "Old line".
                    assert_eq!(among.as_ref().map(HashSet::len), Some(1), "{q}");
                }
                let positions = index.near(&tile_rect(z, x, y), MAX_FEATURES).unwrap();
                let from_index = index_tile(
                    track,
                    &index,
                    &positions,
                    Some(&filter),
                    among.as_ref(),
                    z,
                    x,
                    y,
                    &Budget::unlimited(),
                )
                .unwrap()
                .unwrap();
                let color = filter.color.as_ref().map(|(p, r)| (p.as_str(), *r));
                let props: Vec<(&str, &str, Carries)> = filter
                    .props
                    .iter()
                    .map(|(k, p, r)| (k.as_str(), p.as_str(), *r))
                    .collect();
                let queried = group_tiles(
                    &entry,
                    &[track],
                    None,
                    &filter.sparql,
                    color,
                    &props,
                    z,
                    x,
                    y,
                    None,
                    &view,
                    &Budget::unlimited(),
                )
                .unwrap()
                .remove(0)
                .1;
                assert_eq!(from_index, queried, "{q} at {z}/{x}/{y}");
                drawn_any += usize::from(from_index.len() > 40);
            }
        }
        assert!(drawn_any > 10, "the tiles draw features");
        // Over HTTP: no query for any of them but a text filter's search, and a text facet
        // keeps its query.
        let get = |path: &str| {
            let r = ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap();
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
            body
        };
        let queries = || entry.stats.own_queries.load(Ordering::Relaxed);
        let before = queries();
        for q in cases.iter().filter(|q| !has_q(q)) {
            get(&format!("all/10/524/343.mvt?{q}"));
        }
        assert_eq!(queries(), before, "a filtered tile ran a query");
        // A search once for its words, then shared by the next tiles (#935).
        let mut searched = HashSet::new();
        for q in cases.iter().filter(|q| has_q(q)) {
            let before = queries();
            get(&format!("all/10/524/343.mvt?{q}"));
            let words = q.split('&').find(|kv| kv.starts_with("q=")).unwrap();
            let new = u64::from(searched.insert(words.to_lowercase()));
            assert_eq!(queries(), before + new, "{q}: its search alone, once");
        }
        let before = queries();
        let text = "Track.note.text=old";
        let params = params_of(text);
        let scope = scope_filter(
            &entry,
            &view,
            track,
            &collections,
            None,
            &params,
            false,
            None,
        )
        .unwrap();
        assert!(
            !facet_filter(track, &params, false, None, &scope)
                .unwrap()
                .answered_by(&index)
        );
        get(&format!("all/10/524/343.mvt?{text}"));
        assert!(queries() > before, "a text filter: the query");
        // A write to a graph: the index brought up to date from this one has t0 in it too
        // (#868), and its tiles are those of their queries.
        drop(_slot);
        let r = ureq::post(&format!("{base}/kg/update"))
            .set("Authorization", "Bearer t")
            .set("Content-Type", "application/sparql-update")
            .send_string(
                "INSERT DATA { GRAPH <http://example.com/g2> { \
                 <http://example.com/t0> <http://example.com/source> \"c\" } }",
            )
            .unwrap();
        assert_eq!(r.status(), 200);
        let warmed = warm(&state, &entry, Duration::from_secs(60)).unwrap();
        assert!(warmed.updated > 0, "brought up to date");
        let (collections, version) =
            crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        let track = collections.iter().find(|c| c.id == "Track").unwrap();
        let index = crate::facet_index::of(&entry, &view, version.unwrap(), "Track").unwrap();
        let t0 = index.positions(["http://example.com/t0"])[0];
        let mut graphs: Vec<String> = index
            .values_at(crate::facet_index::GRAPHS, t0)
            .unwrap()
            .iter()
            .map(|t| t.to_string())
            .collect();
        graphs.sort();
        assert_eq!(
            graphs,
            ["<http://example.com/g1>", "<http://example.com/g2>"],
            "t0's graphs"
        );
        let params = params_of("graph=http://example.com/g2");
        let (z, x, y) = (10, 524, 343);
        let scope = scope_filter(
            &entry,
            &view,
            track,
            &collections,
            None,
            &params,
            false,
            None,
        )
        .unwrap();
        let filter = facet_filter(track, &params, false, None, &scope).unwrap();
        assert!(filter.answered_by(&index));
        let positions = index.near(&tile_rect(z, x, y), MAX_FEATURES).unwrap();
        let from_index = index_tile(
            track,
            &index,
            &positions,
            Some(&filter),
            None,
            z,
            x,
            y,
            &Budget::unlimited(),
        )
        .unwrap()
        .unwrap();
        let holds = |f: &str| from_index.windows(f.len()).any(|w| w == f.as_bytes());
        assert!(holds("example.com/t0"), "t0 drawn in g2");
        let queried = group_tiles(
            &entry,
            &[track],
            None,
            &filter.sparql,
            None,
            &[],
            z,
            x,
            y,
            None,
            &view,
            &Budget::unlimited(),
        )
        .unwrap()
        .remove(0)
        .1;
        assert_eq!(from_index, queried);
    }

    /// See [`the_feature_table_holds_what_a_tile_draws`]: t2's drawn geometry has `t2`'s
    /// vertices and first longitude.
    fn check(state: &State, entry: &Entry, t2: (usize, f64)) {
        let (collections, version) =
            crate::ogc::fresh_collections(state, entry, Reader::Map).unwrap();
        let version = version.expect("a data version");
        let view = View::default();
        let mut keys: Vec<&str> = collections.iter().map(|c| c.id.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["element", "site", "track"]);
        let short = |f: &str| f.replace("http://example.com/", "");
        for c in collections.iter() {
            let index = crate::facet_index::of(entry, &view, version, &c.id)
                .unwrap_or_else(|| panic!("{}: no index", c.id));
            // Today's tile query, on the one tile of zoom 0 that holds every feature.
            let (mut tile, _) = drawn_in_tile(
                entry,
                &[c],
                None,
                "",
                0,
                0,
                0,
                None,
                &view,
                &Budget::unlimited(),
            )
            .unwrap();
            let mut tile = tile.remove(&c.id).unwrap_or_default();
            tile.sort_unstable_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
            if c.id == "site" {
                // A geometry in Lambert 72: no table, the tiles read it by their query.
                assert!(!index.has_boxes(), "site");
                assert!(index.drawn.is_empty(), "site");
                assert!(!tile.is_empty(), "site");
                continue;
            }
            let mut table: Vec<(String, geo::Geometry<f64>)> = (0..index.names.len() as u32)
                .filter_map(|i| {
                    let g = index.drawn_at(i)?;
                    Some((short(index.iri(i)), g.geometry.clone()))
                })
                .collect();
            table.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            let tile: Vec<(String, geo::Geometry<f64>)> = tile
                .iter()
                .map(|(f, w)| {
                    let g = parse_wkt_literal(w).expect("a geometry");
                    (short(f.as_str()), g.geometry.clone())
                })
                .collect();
            assert_eq!(table, tile, "{}", c.id);
            let names: Vec<&str> = table.iter().map(|(f, _)| f.as_str()).collect();
            match c.id.as_str() {
                // The tracks are filed under their most specific collection only; e2 has no
                // geometry.
                "element" => assert_eq!(names, ["e1"]),
                "track" => assert_eq!(names, ["t1", "t2", "t3", "t4", "t5"]),
                other => panic!("{other}"),
            }
        }
        // The choices: t1 its own line before its section's, t3 its more detailed line, t4 its
        // point, t5 the more detailed of its two sections' lines.
        let track = collections.iter().find(|c| c.id == "track").unwrap();
        let index = crate::facet_index::of(entry, &view, version, &track.id).unwrap();
        let vertices = |f: &str| {
            use geo::CoordsIter;
            let i = index.positions([format!("http://example.com/{f}").as_str()])[0];
            let g = index.drawn_at(i).unwrap();
            (
                g.geometry.coords_count(),
                g.geometry.coords_iter().next().unwrap().x,
            )
        };
        assert_eq!(vertices("t1"), (2, 4.2));
        assert_eq!(vertices("t2"), t2);
        assert_eq!(vertices("t3"), (3, 4.3));
        assert_eq!(vertices("t4"), (1, 4.5));
        assert_eq!(vertices("t5"), (5, 4.1));
        assert!(index.bytes() > 0);
    }

    /// A map coloured by a facet, and `bins=`, are counted in the facet index once the
    /// warm-up made it, with the same answer as the queries and none of their per-facet queries
    /// (#880): over all of RINF's running tracks the colour's query ran out of memory.
    #[test]
    fn colour_and_bins_are_counted_in_the_facet_index() {
        use std::sync::atomic::Ordering;
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("tiles-colour-from-index");
        let mut ttl = String::from(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
        );
        for i in 0..60u32 {
            // Some tracks with two speeds (coloured by the highest), some with none.
            let speeds = match i % 4 {
                0 => String::new(),
                1 => format!(" ex:speed {} ;", 20 + i * 3),
                2 => format!(" ex:speed {}, {} ;", 10 + i, 100 + i * 2),
                _ => format!(" ex:speed {} ;", 300 - i),
            };
            ttl.push_str(&format!(
                "ex:t{i} a ex:Track ;{speeds} ex:kind \"k{}\" ; \
                 geo:hasGeometry [ geo:asWKT \"POINT({} {})\"^^geo:wktLiteral ] .\n",
                i % 5,
                4.0 + f64::from(i) * 0.01,
                50.0 + f64::from(i % 7) * 0.01
            ));
        }
        // Two tracks without a geometry: the map draws them in no class.
        ttl.push_str("ex:u1 a ex:Track ; ex:speed 55 ; ex:kind \"k1\" .\n");
        ttl.push_str("ex:u2 a ex:Track ; ex:speed 250 ; ex:kind \"k9\" .\n");
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let shapes = "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .\n\
             <urn:my:track> a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
               sh:property [ sh:path ex:speed ; tts:key \"speed\" ; tts:facet tts:Facet-Range ] ,\n\
                 [ sh:path ex:speed ; tts:key \"band\" ; tts:facet tts:Facet-Range ;\n\
                   tts:colorClasses ( [ tts:upTo 100 ; rdfs:label \"slow\" ] [ rdfs:label \"fast\" ] ) ] ,\n\
                 [ sh:path ex:kind ; tts:key \"kind\" ; tts:facet tts:Facet-Values ] .\n";
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(shapes)
            .unwrap();
        assert_eq!(r.status(), 200);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let queries = || entry.stats.own_queries.load(Ordering::Relaxed);
        let facets = |q: &str| -> serde_json::Value {
            let r = ureq::get(&format!("{base}/kg/tiles/facets/track?{q}"))
                .call()
                .unwrap();
            let mut answer: serde_json::Value =
                serde_json::from_str(&r.into_string().unwrap()).unwrap();
            // Not part of the counts.
            answer.as_object_mut().unwrap().remove("query");
            answer
        };
        let cases = [
            "color=speed",
            "color=band",
            "color=kind",
            "bins=4",
            "color=speed&bins=3",
            "color=band&kind=k2",
            "bins=5&track.kind=k1&track.kind=k3",
        ];
        // Counted with queries, before the warm-up made the index.
        let queried: Vec<serde_json::Value> = cases.iter().map(|q| facets(q)).collect();
        let speed = queried[0]["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "speed")
            .unwrap()
            .clone();
        assert!(
            speed["classes"].as_array().is_some_and(|c| c.len() > 2),
            "{speed}"
        );
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let _slot = warm_slot(&entry).expect("no warm-up runs");
        let view = View::default();
        let (_, version) = crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        assert!(crate::facet_index::of(&entry, &view, version.unwrap(), "track").is_some());
        // The same answers from the index, with no query: the features and those without a
        // geometry are the kept counts'. Without a filter; a filter's features are found with
        // their query, as before.
        let plain_before = queries();
        facets("");
        let kept = queries() - plain_before;
        for (q, want) in cases.iter().zip(&queried) {
            let before = queries();
            let got = facets(q);
            assert_eq!(&got, want, "{q}");
            if !q.contains("kind=") {
                assert!(
                    queries() - before <= kept,
                    "{q}: {} queries",
                    queries() - before
                );
            }
        }
    }

    /// A box's facets are counted from the facet index the warm-up made, with no query: the
    /// features of the whole collection, and those without a geometry, are not counted (#887). Their two queries made every box's facets of RINF's running tracks
    /// take 1.5 s after a start, until a write.
    #[test]
    fn a_box_s_facets_after_the_warm_up_take_no_query() {
        use std::sync::atomic::Ordering;
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("tiles-box-facets-kept-counts");
        let mut ttl = String::from(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
        );
        for i in 0..40u32 {
            ttl.push_str(&format!(
                "ex:t{i} a ex:Track ; ex:kind \"k{}\" ; \
                 geo:hasGeometry [ geo:asWKT \"POINT({} 50.5)\"^^geo:wktLiteral ] .\n",
                i % 3,
                4.0 + f64::from(i) * 0.05,
            ));
        }
        // A track without a geometry, which no box keeps.
        ttl.push_str("ex:u1 a ex:Track ; ex:kind \"k1\" .\n");
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let queries = || entry.stats.own_queries.load(Ordering::Relaxed);
        let facets = |q: &str| -> serde_json::Value {
            let r = ureq::get(&format!("{base}/kg/tiles/facets/Track?{q}"))
                .call()
                .unwrap();
            serde_json::from_str(&r.into_string().unwrap()).unwrap()
        };
        let boxes = [
            "bbox=4.0,50.0,4.5,51.0",
            "bbox=5.0,50.0,6.0,51.0",
            "bbox=0,0,1,1",
        ];
        // Counted with queries, before the warm-up made the index.
        let queried: Vec<serde_json::Value> = boxes.iter().map(|q| facets(q)).collect();
        assert_eq!(queried[0]["features"], 11, "{}", queried[0]);
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let _slot = warm_slot(&entry).expect("no warm-up runs");
        let (_, version) = crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        assert!(
            crate::facet_index::of(&entry, &View::default(), version.unwrap(), "Track").is_some()
        );
        for (q, want) in boxes.iter().zip(&queried) {
            let before = queries();
            let got = facets(q);
            assert_eq!(&got, want, "{q}");
            assert_eq!(queries() - before, 0, "{q}");
        }
    }

    /// The warm-up names a collection whose facet index holds no boxes though its time did
    /// not run out (#887): one with geometries in another CRS.
    #[test]
    fn the_warm_up_names_a_collection_without_boxes() {
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("tiles-boxless");
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:a a ex:Station ; geo:hasGeometry ex:ga . ex:ga geo:asWKT \"POINT(4.4 50.8)\"^^geo:wktLiteral .\n\
                 ex:l a ex:Lamberted ; geo:hasGeometry ex:gl . ex:gl geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)\"^^geo:wktLiteral .\n\
                 ex:l2 a ex:Lamberted .\n"
                    .as_bytes(),
            )
            .unwrap();
        // Its queries' answers kept, to show which queries a request runs.
        engine.set_result_cache(16 << 20);
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let warmed = warm(&state, &entry, Duration::from_secs(60)).unwrap();
        assert_eq!(warmed.boxless, ["Lamberted"]);
        assert!(warmed.unindexed.is_empty());
        // Its box filters are counted with queries, which name its features without a
        // geometry rather than test each feature for one (#946): the kept counts the warm-up
        // made are not taken there, so its queries are those it runs without them.
        let _slot = warm_slot(&entry).expect("no warm-up runs");
        let facets = || -> serde_json::Value {
            let r = ureq::get(&format!(
                "{base}/kg/tiles/facets/Lamberted?bbox=4.0,50.0,5.0,51.0"
            ))
            .call()
            .unwrap();
            serde_json::from_str(&r.into_string().unwrap()).unwrap()
        };
        let (_, version) = crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        let key = (
            entry.id,
            View::default().fingerprint(),
            version.unwrap(),
            "Lamberted".to_owned(),
        );
        assert!(
            entry
                .map
                .tiles
                .unfiltered
                .lock()
                .unwrap()
                .contains_key(&key)
        );
        let with_kept = facets();
        let kept = entry.map.tiles.unfiltered.lock().unwrap().remove(&key);
        let misses = entry.engine.result_cache_stats().misses;
        let without_kept = facets();
        assert_eq!(with_kept, without_kept);
        assert_eq!(entry.engine.result_cache_stats().misses, misses, "{kept:?}");
    }

    #[test]
    fn shape_keys_are_equal_for_the_same_shape_only() {
        use geo::{Geometry, LineString, MultiPoint, Point};
        let line = |c: &[(f64, f64)]| Geometry::LineString(LineString::from(c.to_vec()));
        let a = line(&[(1.0, 2.0), (3.0, 4.0)]);
        assert_eq!(shape_key(&a), shape_key(&a.clone()));
        assert_ne!(shape_key(&a), shape_key(&line(&[(1.0, 2.0), (3.0, 5.0)])));
        assert_ne!(shape_key(&a), shape_key(&line(&[(3.0, 4.0), (1.0, 2.0)])));
        // A point and a multipoint of it are drawn alike but were never the same key.
        let p = Geometry::Point(Point::new(1.0, 2.0));
        let m = Geometry::MultiPoint(MultiPoint(vec![Point::new(1.0, 2.0)]));
        assert_ne!(shape_key(&p), shape_key(&m));
        assert_ne!(shape_key(&p), shape_key(&line(&[(1.0, 2.0)])));
    }

    /// The facets under an `area` of a geometry (#879) are counted in the facet index once
    /// the warm-up made it, from the features' boxes and geometries, with no query, and are
    /// those its queries counted before: a polygon, a point and a distance, each relation, and
    /// a feature whose geometries are a point and a line, through either way of its path.
    #[test]
    fn facets_under_an_area_are_counted_in_the_index() {
        use std::sync::atomic::Ordering;
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("facets-area-index");
        let wkt = |w: &str| format!("\"{w}\"^^geo:wktLiteral");
        let ttl = format!(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             ex:sec1 ex:own [ geo:asWKT {sec1} ] .\n\
             ex:t1 a ex:Track ; ex:kind \"a\" ; ex:own [ geo:asWKT {t1} ] .\n\
             ex:t2 a ex:Track ; ex:kind \"b\" ; ex:partOf ex:sec1 .\n\
             ex:t3 a ex:Track ; ex:kind \"a\" ; ex:own [ geo:asWKT {t3a} ], [ geo:asWKT {t3b} ] .\n\
             ex:t4 a ex:Track ; ex:kind \"b\" ; ex:own [ geo:asWKT {t4} ] .\n\
             ex:t5 a ex:Track ; ex:kind \"c\" ; ex:own [ geo:asWKT {t5} ] .\n\
             ex:t6 a ex:Track ; ex:kind \"c\" .\n",
            sec1 = wkt("LINESTRING(4.0 50.0, 4.2 50.2)"),
            t1 = wkt("LINESTRING(4.05 50.0, 4.05 50.3)"),
            t3a = wkt("POINT(4.6 50.6)"),
            t3b = wkt("LINESTRING(4.15 50.05, 4.18 50.08)"),
            t4 = wkt("POINT(4.3 50.1)"),
            t5 = wkt("POLYGON((4.5 50.5, 4.7 50.5, 4.7 50.7, 4.5 50.7, 4.5 50.5))"),
        );
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let shapes = "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .\n\
             <urn:my:track> a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
               tts:geometry [ sh:path [ sh:alternativePath ( ( ex:own geo:asWKT ) ( ex:partOf ex:own geo:asWKT ) ) ] ] ;\n\
               sh:property [ sh:path ex:kind ; tts:key \"kind\" ; tts:facet tts:Facet-Values ] .\n";
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(shapes)
            .unwrap();
        assert_eq!(r.status(), 200);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let facets = |query: &str| -> serde_json::Value {
            let r = ureq::get(&format!("{base}/kg/tiles/facets/track?{query}"))
                .call()
                .unwrap();
            let mut out: serde_json::Value =
                serde_json::from_str(&r.into_string().unwrap()).unwrap();
            out.as_object_mut().unwrap().remove("query");
            out
        };
        let polygon =
            "POLYGON((4.1%2050.0,%204.4%2050.0,%204.4%2050.2,%204.1%2050.2,%204.1%2050.0))";
        let queries: Vec<String> = vec![
            format!("area={polygon}"),
            format!("area={polygon}&rel=within"),
            format!("area={polygon}&rel=contains"),
            format!("area={polygon}&rel=disjoint"),
            format!("area={polygon}&rel=crosses"),
            "area=POINT(4.6%2050.6)".to_owned(),
            "area=POINT(4.6%2050.6)&rel=within".to_owned(),
            "area=POINT(4.3%2050.1)&rel=dwithin&dist=10000".to_owned(),
            "area=POINT(4.3%2050.1)&rel=dwithin&dist=20000".to_owned(),
            "area=LINESTRING(4.0%2050.1,%204.3%2050.1)&rel=dwithin&dist=500".to_owned(),
        ];
        let counted = |query: &str| facets(query)["features"].as_u64().unwrap();
        // The features without a geometry (t6) are read once for the data version, not again
        // for each filter: a second filtered request runs fewer queries than the first.
        let ran = || entry.stats.own_queries.load(Ordering::Relaxed);
        let ran_by = |query: &str| {
            let before = ran();
            assert_eq!(counted(query), 2, "{query}");
            ran() - before
        };
        let first = ran_by("kind=b");
        assert!(
            ran_by("kind=a") < first,
            "the features without a geometry again"
        );
        // Spot checks of the queries' answers: the polygon meets sec1 (t2), t3's line and t4;
        // t1 and t5 are apart from it (t6 has no geometry); t3's point and t5 meet the point.
        assert_eq!(counted(&queries[0]), 3);
        assert_eq!(counted(&queries[3]), 2);
        assert_eq!(counted(&queries[5]), 2);
        let by_queries: Vec<serde_json::Value> = queries.iter().map(|q| facets(q)).collect();
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        // No warm-up in the background while the queries are counted.
        let _slot = warm_slot(&entry).expect("no warm-up runs");
        for (query, before) in queries.iter().zip(&by_queries) {
            let ran_before = ran();
            assert_eq!(&facets(query), before, "{query}");
            assert_eq!(ran(), ran_before, "{query}: a query ran");
        }
        // With a facet filter too: the area's features from the index, the filter on those.
        let both = format!("area={polygon}&kind=a");
        let ran_before = ran();
        assert_eq!(facets(&both)["features"], 1, "t3");
        assert!(ran() > ran_before, "the facet filter's query");
    }

    /// Facet filters with a box are tested in the facet index (#1544), the facets with
    /// filters of their own too: the same counts as their queries, and none run. Each of those
    /// queries tested the box on every feature again; a country's filtered facets of RINF's 31
    /// collections took minutes and gigabytes, and a few at once took the server's memory.
    #[test]
    fn filtered_facets_in_a_box_are_counted_in_the_index() {
        use std::sync::atomic::Ordering;
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("facets-filter-index");
        let mut ttl = String::from(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
        );
        for i in 0..40 {
            let x = 4.0 + f64::from(i) * 0.05;
            let kind = ["a", "b", "c"][i as usize % 3];
            let owner = ["x", "y"][i as usize % 2];
            ttl.push_str(&format!(
                "ex:t{i} a ex:Track ; ex:kind \"{kind}\" ; ex:owner ex:{owner} ; ex:nr {i} ; geo:hasGeometry \
                 [ geo:asWKT \"LINESTRING({x} 50.0, {x} 50.01)\"^^geo:wktLiteral ] .\n"
            ));
        }
        // One without a geometry, which the map does not draw.
        ttl.push_str("ex:t99 a ex:Track ; ex:kind \"a\" ; ex:owner ex:x .\n");
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let shapes = "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .\n\
             <urn:my:track> a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
               sh:property [ sh:path ex:kind ; tts:key \"kind\" ; tts:facet tts:Facet-Values ] ;\n\
               sh:property [ sh:path ex:owner ; tts:key \"owner\" ; tts:facet tts:Facet-Values ] ;\n\
               sh:property [ sh:path ex:nr ; tts:key \"nr\" ; tts:facet tts:Facet-Range ] .\n";
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(shapes)
            .unwrap();
        assert_eq!(r.status(), 200);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let facets = |query: &str| -> serde_json::Value {
            let r = ureq::get(&format!("{base}/kg/tiles/facets/track?{query}"))
                .call()
                .unwrap();
            let mut out: serde_json::Value =
                serde_json::from_str(&r.into_string().unwrap()).unwrap();
            out.as_object_mut().unwrap().remove("query");
            out
        };
        let owner_x = "owner=http%3A%2F%2Fexample.com%2Fx";
        let queries: Vec<String> = vec![
            "kind=a".to_owned(),
            format!("kind=a&{owner_x}"),
            "bbox=4.2,49.9,5.0,50.1&kind=a".to_owned(),
            format!("bbox=4.2,49.9,5.0,50.1&kind=a&kind=b&{owner_x}"),
            "bbox=4.2,49.9,5.0,50.1&kind=c&kind.missing=true".to_owned(),
            "kind=a&nr.min=8&nr.max=20&filtered=true".to_owned(),
            "bbox=4.2,49.9,5.0,50.1&kind=a&nr.min=8&filtered=true".to_owned(),
        ];
        // Counted with queries before the facet indexes are made.
        let by_queries: Vec<serde_json::Value> = queries.iter().map(|q| facets(q)).collect();
        // Spot checks: t0..t39 at x = 4.0 + i/20; the box holds t4..t20; kind a is i % 3 == 0,
        // owner x i even.
        assert_eq!(by_queries[0]["features"], 14);
        assert_eq!(by_queries[2]["features"], 5, "t6, t9, t12, t15 and t18");
        // Without `filtered`, a facet's counts leave out its own filter (#2423).
        let kinds = |answer: &serde_json::Value| -> Vec<(String, u64)> {
            let mut facets = answer["facets"].as_array().unwrap().iter();
            let kind = facets.find(|f| f["key"] == "kind").unwrap();
            let values = kind["values"].as_array().unwrap();
            let one = |v: &serde_json::Value| {
                (
                    v["value"].as_str().unwrap().to_owned(),
                    v["count"].as_u64().unwrap(),
                )
            };
            values.iter().map(one).collect()
        };
        assert_eq!(kinds(&by_queries[2]).len(), 3);
        // t9, t12, t15 and t18, with nothing of what the filters leave out.
        for filtered in &by_queries[5..] {
            assert_eq!(filtered["features"], 4);
            assert_eq!(kinds(filtered), [("a".to_owned(), 4)]);
            let mut facets = filtered["facets"].as_array().unwrap().iter();
            let nr = facets.find(|f| f["key"] == "nr").unwrap();
            assert_eq!((&nr["min"], &nr["max"]), (&9.0.into(), &18.0.into()));
        }
        let refused = ureq::get(&format!("{base}/kg/tiles/facets/track?filtered=1")).call();
        assert!(matches!(refused, Err(ureq::Error::Status(400, _))));
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        // No warm-up in the background while the queries are counted.
        let _slot = warm_slot(&entry).expect("no warm-up runs");
        let ran = || entry.stats.own_queries.load(Ordering::Relaxed);
        for (query, before) in queries.iter().zip(&by_queries) {
            let ran_before = ran();
            assert_eq!(&facets(query), before, "{query}");
            if query.starts_with("bbox") {
                assert_eq!(ran(), ran_before, "{query}: a query ran");
            }
        }
    }

    /// A computed facet that timed out while the facet indexes were being made has its values
    /// once they are ready (#2193), also when its request ends after that. A failure with the
    /// index there is remembered.
    #[test]
    fn a_failed_computed_facet_is_answered_once_the_index_is_ready() {
        use std::sync::atomic::Ordering;
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("facets-failed-before-index");
        let mut ttl = String::from(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
        );
        for i in 0..10 {
            ttl.push_str(&format!(
                "ex:t{i} a ex:Track ; ex:speed {i} ; \
                 geo:hasGeometry [ geo:asWKT \"POINT(4.{i} 50.8)\"^^geo:wktLiteral ] .\n"
            ));
        }
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        // Seconds for the index and the warm-up, too long for a request of LIMIT.
        let shapes = "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .\n\
             <urn:my:track> a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
               sh:property [ sh:path ex:speed ; tts:key \"slow\" ; tts:facet tts:Facet-Values ;\n\
                 tts:select \"\"\"$this ?p ?o . ?a ?b ?c . ?d ?e ?g . ?h ?i ?j .\n\
                   BIND(\"yes\" AS ?value)\"\"\" ] .\n";
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(shapes)
            .unwrap();
        assert_eq!(r.status(), 200);
        const LIMIT: Duration = Duration::from_millis(400);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let _slot = warm_slot(&entry).expect("no warm-up runs");
        let (collections, version) =
            crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        let version = version.expect("a data version");
        let track = &collections[0];
        assert_eq!((collections.len(), track.id.as_str()), (1, "track"));
        let view = View::default();
        // The facet as a request of LIMIT gets it, and the queries that ran for the request.
        let asked = || {
            let before = entry.stats.own_queries.load(Ordering::Relaxed);
            let none = Params(Vec::new());
            let counts = facet_counts(
                &entry,
                track,
                &collections,
                &none,
                Some(LIMIT),
                &view,
                Some(version),
                None,
                false,
            )
            .unwrap();
            let ran = entry.stats.own_queries.load(Ordering::Relaxed) - before;
            assert_eq!(counts["features"], 10, "{counts}");
            (counts["facets"][0].clone(), ran)
        };
        let failed = |facet: &serde_json::Value| facet["error"] == crate::TIMED_OUT;
        let with_values = |facet: &serde_json::Value| {
            facet["error"].is_null() && facet["values"][0]["count"] == 10
        };
        let start_again = || {
            crate::facet_index::forget(&entry, &view, version, &track.id);
            entry.map.tiles.clear();
            lock(&entry.map.tiles.failed).clear();
        };

        // Without an index the failure is remembered, and so it is with one that lacks the
        // facet, its own query having failed too.
        let (facet, _) = asked();
        assert!(failed(&facet), "{facet}");
        let (facet, ran) = asked();
        assert!(failed(&facet) && ran == 0, "{ran} queries: {facet}");
        let without = crate::facet_index::make(&entry, track, || Some(LIMIT), &view).unwrap();
        crate::facet_index::keep(&entry, &view, version, &track.id, without);
        let (facet, ran) = asked();
        assert!(failed(&facet) && ran > 0, "{ran} queries: {facet}");
        let (facet, ran) = asked();
        assert!(failed(&facet) && ran == 0, "{ran} queries: {facet}");

        // The index is ready while a request runs without it: that one fails, the next does not.
        start_again();
        let index =
            crate::facet_index::make(&entry, track, || Some(Duration::from_secs(120)), &view)
                .unwrap();
        std::thread::scope(|scope| {
            let running = scope.spawn(asked);
            std::thread::sleep(LIMIT / 4);
            crate::facet_index::keep(&entry, &view, version, &track.id, index);
            let (facet, _) = running.join().unwrap();
            assert!(failed(&facet), "{facet}");
        });
        let (facet, _) = asked();
        assert!(with_values(&facet), "{facet}");

        // The warm-up makes it after the request.
        start_again();
        let (facet, _) = asked();
        assert!(failed(&facet), "{facet}");
        warm(&state, &entry, Duration::from_secs(120)).unwrap();
        let (facet, _) = asked();
        assert!(with_values(&facet), "{facet}");
    }

    /// An area's exact test in the facet index ends at the request's deadline (#879), with
    /// the `503` of a query's timeout: an exact distance to a long line can take tens of
    /// milliseconds a feature, and a large area meets many.
    #[test]
    fn an_area_in_the_facet_index_ends_at_the_deadline() {
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("facets-area-deadline");
        let mut ttl = String::from(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
        );
        for i in 0..200 {
            let x = 4.0 + f64::from(i) * 0.001;
            ttl.push_str(&format!(
                "ex:t{i} a ex:Track ; geo:hasGeometry [ geo:asWKT \
                 \"LINESTRING({x} 50.0, {x} 50.01)\"^^geo:wktLiteral ] .\n"
            ));
        }
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let shapes = "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .\n\
             <urn:my:track> a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .\n";
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(shapes)
            .unwrap();
        assert_eq!(r.status(), 200);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let (_, version) = crate::ogc::fresh_collections(&state, &entry, Reader::Map).unwrap();
        let index =
            crate::facet_index::of(&entry, &View::default(), version.unwrap(), "track").unwrap();
        let test = crate::area::AreaTest {
            wkt: "LINESTRING(4.0 50.005, 4.3 50.005)".to_owned(),
            window: "POLYGON((3.9 49.9, 4.4 49.9, 4.4 50.1, 3.9 50.1, 3.9 49.9))".to_owned(),
            function: "http://www.opengis.net/def/function/geosparql/distance".to_owned(),
            dist: Some(1000.0),
            disjoint: false,
        };
        let all = index
            .related(&test, None)
            .unwrap()
            .expect("tested in the index");
        assert_eq!(all.len(), 200);
        let far = std::time::Instant::now() + Duration::from_secs(600);
        assert_eq!(index.related(&test, Some(far)).unwrap(), Some(all));
        let past = std::time::Instant::now();
        let error = index.related(&test, Some(past)).unwrap_err();
        assert_eq!((error.0, error.1.as_str()), (503, crate::TIMED_OUT));

        // A line that crosses each track thousands of times is refused.
        let zigzag: Vec<_> = (0..6000_u32)
            .map(|i| {
                let x = if i % 2 == 0 { 3.95 } else { 4.35 };
                format!("{x} {}", 50.0 + f64::from(i) / 6e5)
            })
            .collect();
        let test = crate::area::AreaTest {
            wkt: format!("LINESTRING({})", zigzag.join(", ")),
            function: "http://www.opengis.net/def/function/geosparql/sfCrosses".to_owned(),
            dist: None,
            ..test
        };
        let memory = tripletrail::store::with_join_memory;
        let error = memory(1 << 19, || index.related(&test, Some(far))).unwrap_err();
        assert!(super::out_of_memory(&error), "{}", error.1);
    }

    /// A text filter's features are found once for the data version and shared by the
    /// collections, the facets, the feature list and the tiles that ask (#935), with the same
    /// answers as their queries before the warm-up: also under a facet filter, a box, and for
    /// the features without a geometry.
    #[test]
    fn a_text_search_is_shared_by_the_facets_list_and_tiles() {
        use std::sync::atomic::Ordering;
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let dir = tripletrail_testdir::tempdir("tiles-shared-search");
        let ttl = "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             ex:t1 a ex:Track ; rdfs:label \"Old line\" ; ex:kind \"a\" ; geo:hasGeometry [ geo:asWKT \"POINT(4.0 50.0)\"^^geo:wktLiteral ] .\n\
             ex:t2 a ex:Track ; rdfs:label \"New line\" ; ex:kind \"b\" ; geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n\
             ex:t3 a ex:Track ; rdfs:label \"Line three\" ; ex:kind \"a\" ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.1 50.1, 4.2 50.2)\"^^geo:wktLiteral ] .\n\
             ex:t4 a ex:Track ; rdfs:label \"Other\" ; ex:kind \"b\" ; geo:hasGeometry [ geo:asWKT \"POINT(4.05 50.05)\"^^geo:wktLiteral ] .\n\
             ex:t5 a ex:Track ; rdfs:label \"Line five\" ; ex:kind \"c\" .\n\
             ex:t6 a ex:Track ; ex:kind \"c\" .\n\
             ex:s1 a ex:Site ; rdfs:label \"Line site\" ; geo:hasGeometry [ geo:asWKT \"POINT(4.06 50.06)\"^^geo:wktLiteral ] .\n\
             ex:s2 a ex:Site ; rdfs:label \"Depot\" ; geo:hasGeometry [ geo:asWKT \"POINT(4.07 50.07)\"^^geo:wktLiteral ] .\n";
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let shapes = "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .\n\
             <urn:my:track> a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
               sh:property [ sh:path ex:kind ; tts:key \"kind\" ; tts:facet tts:Facet-Values ] .\n\
             <urn:my:site> a sh:NodeShape ; sh:targetClass ex:Site ; tts:key \"site\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .\n";
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(shapes)
            .unwrap();
        assert_eq!(r.status(), 200);
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let get = |path: &str| -> Vec<u8> {
            let r = ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap();
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut r.into_reader(), &mut bytes).unwrap();
            bytes
        };
        let json = |path: &str| -> serde_json::Value {
            let mut out: serde_json::Value = serde_json::from_slice(&get(path)).unwrap();
            for c in out["collections"].as_array_mut().into_iter().flatten() {
                c.as_object_mut().unwrap().remove("query");
            }
            out
        };
        let both = "collection=track&collection=site";
        let cases = [
            "q=line",
            "q=line&track.kind=a",
            "q=line&track.kind=c",
            "q=old",
            "q=nothing",
            "q=line&bbox=3.9,49.9,4.15,50.15",
            "q=line&track.kind=b&bbox=3.9,49.9,4.6,50.6",
        ];
        let answers = |q: &str| {
            (
                json(&format!("facets?{both}&{q}")),
                json(&format!("features?{both}&{q}")),
                get(&format!("all/5/16/10.mvt?{both}&{q}")),
            )
        };
        let by_queries: Vec<_> = cases.iter().map(|q| answers(q)).collect();
        assert_eq!(by_queries[0].0["features"], 4, "{}", by_queries[0].0);
        assert_eq!(by_queries[0].1["total"], 5, "{}", by_queries[0].1);
        warm(&state, &entry, Duration::from_secs(60)).unwrap();
        let _slot = warm_slot(&entry).expect("no warm-up runs");
        for (q, before) in cases.iter().zip(&by_queries) {
            let after = answers(q);
            assert_eq!(after.0, before.0, "facets {q}");
            assert_eq!(after.1, before.1, "features {q}");
            assert_eq!(after.2, before.2, "tile {q}");
        }
        // Each search was found once, for both collections and all three: kept.
        assert_eq!(entry.map.matches.len(), 3);
        // Again, with other filters: no search, the facets counted in the index.
        let ran = || entry.stats.own_queries.load(Ordering::Relaxed);
        let ran_by = |path: &str| {
            let before = ran();
            get(path);
            ran() - before
        };
        let plain = ran_by(&format!("facets?{both}&track.kind=b"));
        let searched = ran_by(&format!("facets?{both}&q=line&track.kind=b"));
        // The facets of both counted in the index (#1544), the plain ones too: what is left is
        // the features without a geometry, and with q the sites' total, which the plain request
        // finds kept (its sites have no filter).
        assert!(
            searched <= plain + 1,
            "{searched} queries with q, {plain} without"
        );
        // Only t5, the one feature without a geometry the search found, is tested.
        assert_eq!(ran_by(&format!("features?{both}&q=line&track.kind=b")), 1);
        assert_eq!(
            ran_by(&format!("all/4/8/5.mvt?{both}&q=line&track.kind=b")),
            0
        );
        assert_eq!(entry.map.matches.len(), 3);
    }
}
