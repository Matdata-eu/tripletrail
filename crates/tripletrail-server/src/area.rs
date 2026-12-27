//! The spatial filter of the map, the OGC API's items (#33) and the search (#1645): the features
//! with a geometry in a relation to an area.
//!
//! - `area`: a geometry, as WKT (CRS84 unless it names its CRS first, as a `geo:wktLiteral`
//!   does), or the IRI of a resource whose geometry (`geo:asWKT`, or through
//!   `geo:hasGeometry`) is the area, read under the caller's view, or `layer:{id}`: the
//!   features of another collection, with that collection's own filters (`{id}.{key}=…`), as
//!   the map's "select by location" takes them (a feature is then never its own area);
//! - `rel`: `intersects` (the default), `within`, `contains`, `touches`, `crosses`,
//!   `overlaps`, `disjoint` or `dwithin`, as `geof:sf…` judges it between one of the feature's
//!   geometries and the area (`disjoint`: none of its geometries meets the area);
//! - `dist`: metres, for `dwithin` (and only for it): the features with a geometry at most
//!   that far from the area, as `geof:distance` measures it.
//!
//! The candidates come from the spatial index (the area's box, widened by `dist`), and the
//! exact test runs on those only.

use crate::admin::Entry;
use crate::geometry_ways::Ways;
use crate::ogc::{Collection, run};
use crate::{HttpError, Params, View};
use geo::BoundingRect;
use std::collections::HashSet;
use std::time::Duration;
use tripletrail::geo::{Crs, wkt_literal};
use tripletrail::oxigraph::model::{Literal, NamedNode, Term};

const GEO: &str = "http://www.opengis.net/ont/geosparql#";
const GEOF: &str = "http://www.opengis.net/def/function/geosparql/";
const WKT: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";
const METRE: &str = "http://www.opengis.net/def/uom/OGC/1.0/metre";

/// The longest WKT an `area` may be, in bytes.
const MAX_WKT: usize = 200_000;
/// The longest `dist`, in metres.
pub(crate) const MAX_DIST: f64 = 1_000_000.0;
/// How long reading the geometry of an `area` IRI may take.
const LOOKUP: Duration = Duration::from_secs(10);

/// The filter as SPARQL over `?f`, and its part of a cache key.
pub(crate) struct AreaFilter {
    pub(crate) sparql: String,
    pub(crate) signature: String,
    /// The test itself, for an area given as a geometry (WKT or an IRI), so that a reader
    /// with the features' geometries at hand (the map's facet index) can make it there (#879).
    pub(crate) test: Option<AreaTest>,
}

/// An `area` filter as a test of geometries, as [`AreaFilter::sparql`] makes it.
#[derive(Clone, Debug)]
pub(crate) struct AreaTest {
    /// The area, CRS84 WKT.
    pub(crate) wkt: String,
    /// Where the features that may pass are: the area's box, widened by `dist` (CRS84 WKT).
    pub(crate) window: String,
    /// The `geof:` function a feature's geometry is tested with against the area:
    /// `geof:distance` (in metres, at most `dist`) or a `geof:sf…` relation.
    pub(crate) function: String,
    pub(crate) dist: Option<f64>,
    /// `rel=disjoint`: the features with a geometry, none of which intersects the area.
    pub(crate) disjoint: bool,
}

/// A spatial relation of `rel`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rel {
    Intersects,
    Within,
    Contains,
    Touches,
    Crosses,
    Overlaps,
    Disjoint,
    DWithin,
}

impl Rel {
    fn parse(text: &str) -> Result<Self, HttpError> {
        Ok(match text.trim().to_ascii_lowercase().as_str() {
            "" | "intersects" => Self::Intersects,
            "within" => Self::Within,
            "contains" => Self::Contains,
            "touches" => Self::Touches,
            "crosses" => Self::Crosses,
            "overlaps" => Self::Overlaps,
            "disjoint" => Self::Disjoint,
            "dwithin" => Self::DWithin,
            other => {
                return Err(HttpError::bad_request(format!(
                    "rel={other}: one of intersects, within, contains, touches, crosses, \
                     overlaps, disjoint, dwithin"
                )));
            }
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Intersects => "intersects",
            Self::Within => "within",
            Self::Contains => "contains",
            Self::Touches => "touches",
            Self::Crosses => "crosses",
            Self::Overlaps => "overlaps",
            Self::Disjoint => "disjoint",
            Self::DWithin => "dwithin",
        }
    }

    /// The `geof:sf…` function that tests it.
    fn function(self) -> &'static str {
        match self {
            Self::Intersects | Self::Disjoint | Self::DWithin => "sfIntersects",
            Self::Within => "sfWithin",
            Self::Contains => "sfContains",
            Self::Touches => "sfTouches",
            Self::Crosses => "sfCrosses",
            Self::Overlaps => "sfOverlaps",
        }
    }
}

/// The prefix of an `area` that names a collection: `layer:{id}`.
pub(crate) const LAYER: &str = "layer:";

/// The spatial filter of `params` on `collection`'s features, or `None` without an `area`.
/// `layers`: the collections an `area=layer:{id}` may name, and `window` (CRS84 WKT) the
/// area a tile draws, which bounds the join with such a layer. `many`: the rest of the query
/// keeps many features (counts over a whole class), rather than a few (a tile's, a page's);
/// it decides how `disjoint` is tested. `timeout`: the request's, for the work done here
/// (an `area=layer:{id}` join).
#[allow(clippy::too_many_arguments)]
pub(crate) fn area_filter(
    entry: &Entry,
    view: &View,
    collection: &Collection,
    layers: &[Collection],
    window: Option<&str>,
    params: &Params,
    many: bool,
    timeout: Option<Duration>,
) -> Result<Option<AreaFilter>, HttpError> {
    let Some(area) = params.get("area").filter(|a| !a.trim().is_empty()) else {
        if params.get("rel").is_some() || params.get("dist").is_some() {
            return Err(HttpError::bad_request("rel and dist need an area"));
        }
        return Ok(None);
    };
    let spec = AreaSpec::parse(area, params.get("rel"), params.get("dist"))?;
    if let Some(id) = spec.layer() {
        let on = LayerArea {
            collection,
            layers,
            window,
        };
        return layer_filter(entry, view, &on, id, spec.rel, spec.dist, params, timeout).map(Some);
    }
    let area = spec.read(entry, view)?;
    Ok(Some(area.filter(
        &collection.geometry,
        "?f",
        many,
        Some((entry, view)),
    )))
}

/// A `dist`: metres, from 0 to [`MAX_DIST`].
pub(crate) fn metres(dist: &str) -> Result<f64, HttpError> {
    match dist.trim().parse::<f64>() {
        Ok(d) if (0.0..=MAX_DIST).contains(&d) => Ok(d),
        _ => Err(HttpError::bad_request(format!(
            "dist={dist}: metres, from 0 to {MAX_DIST}"
        ))),
    }
}

/// An area, a relation to it and a distance, as asked for: the `area`, `rel` and `dist` of the
/// map and the OGC API's items, and the `area` object of a search (#1645).
#[derive(Clone, Debug)]
pub(crate) struct AreaSpec {
    /// WKT, a resource's IRI, or `layer:{id}`.
    area: String,
    rel: Rel,
    /// Metres; 0 but for `dwithin`.
    dist: f64,
}

impl AreaSpec {
    pub(crate) fn parse(
        area: &str,
        rel: Option<&str>,
        dist: Option<&str>,
    ) -> Result<Self, HttpError> {
        let rel = Rel::parse(rel.unwrap_or_default())?;
        let dist = match (rel, dist) {
            (Rel::DWithin, Some(d)) => metres(d)?,
            (Rel::DWithin, None) => {
                return Err(HttpError::bad_request("rel=dwithin needs a dist"));
            }
            (_, Some(_)) => return Err(HttpError::bad_request("dist goes only with rel=dwithin")),
            (_, None) => 0.0,
        };
        Ok(Self {
            area: area.trim().to_owned(),
            rel,
            dist,
        })
    }

    /// The collection an area `layer:{id}` names.
    pub(crate) fn layer(&self) -> Option<&str> {
        self.area.strip_prefix(LAYER).map(str::trim)
    }

    /// The area with its geometry: its WKT, or that of the resource its IRI names, read under
    /// `view`.
    pub(crate) fn read(&self, entry: &Entry, view: &View) -> Result<Area, HttpError> {
        // A box over more than half the world is that box for a distance too.
        let geometry = tripletrail::geo::as_drawn(area_geometry(entry, view, &self.area)?);
        let Term::Literal(literal) = wkt_literal(&geometry, &Crs::Crs84) else {
            unreachable!("a WKT literal")
        };
        let wkt = literal.value().to_owned();
        // The candidates: the area's box, widened by dist for dwithin.
        let window = match self.rel {
            Rel::DWithin => widened_box(&geometry, self.dist),
            _ => wkt.clone(),
        };
        Ok(Area {
            wkt,
            window,
            rel: self.rel,
            dist: self.dist,
        })
    }
}

/// An area whose geometry is read ([`AreaSpec::read`]).
#[derive(Clone, Debug)]
pub(crate) struct Area {
    /// CRS84 WKT.
    wkt: String,
    /// Where the features that may pass are (see [`AreaTest::window`]).
    window: String,
    rel: Rel,
    dist: f64,
}

impl Area {
    /// The filter on `s` (a variable, as SPARQL text), whose geometries `ways` gives. With
    /// `near`, a line way reads only the lines near the area ([`Ways::near`]) and the area's box
    /// stands beside each way for the spatial index; without it, the SPARQL is plain, to be
    /// read and to run elsewhere. `many`: see [`area_filter`].
    pub(crate) fn filter(
        &self,
        ways: &Ways,
        s: &str,
        many: bool,
        near: Option<(&Entry, &View)>,
    ) -> AreaFilter {
        let Self {
            wkt,
            window,
            rel,
            dist,
        } = self;
        let (rel, dist) = (*rel, *dist);
        let hinted = near.is_some();
        let ways = match near {
            Some((entry, view)) => ways.near(entry, view, s, window),
            None => ways.clone(),
        };
        let area_term = Literal::new_typed_literal(wkt, NamedNode::new_unchecked(WKT)).to_string();
        let test = match rel {
            Rel::DWithin => format!("<{GEOF}distance>(?areaW, {area_term}, <{METRE}>) <= {dist:?}"),
            _ => format!("<{GEOF}{}>(?areaW, {area_term})", rel.function()),
        };
        // The candidates' geometries meet the window: beside each way, so that the spatial index
        // finds them, as for `bbox` (#881: `rel=within` read every feature's geometries, 50 times
        // slower). Not for disjoint, whose geometries need not meet it, nor for dwithin, whose
        // distance the index answers.
        let beside = match rel {
            // The test itself is that one.
            Rel::Intersects => format!("FILTER({test})"),
            Rel::Disjoint | Rel::DWithin => String::new(),
            _ if !hinted => String::new(),
            _ => format!(
                "FILTER(<{GEOF}sfIntersects>(?areaW, {}))",
                Literal::new_typed_literal(window, NamedNode::new_unchecked(WKT))
            ),
        };
        let after = match rel {
            Rel::Intersects => String::new(),
            _ => format!(" FILTER({test})"),
        };
        let meeting = format!(
            "SELECT DISTINCT {s} WHERE {{ {}{after} }}",
            ways.filtered(s, "?areaW", &beside)
        );
        // Disjoint: the features that meet the area taken away, all at once for many features,
        // or tested on each of a few (a tile's, a page's: 10 to 50 times faster there). The
        // tiles, facets and items read only features with a geometry, so one without any is
        // never kept.
        let sparql = match rel {
            Rel::Disjoint if many => format!(" MINUS {{ {meeting} }}"),
            Rel::Disjoint => format!(
                " FILTER NOT EXISTS {{ {} FILTER({test}) }}",
                ways.pattern(s, "?areaW")
            ),
            _ => format!(" {{ {meeting} }}"),
        };
        // The area itself in the key while it is short, its hash beyond.
        let area_key = if wkt.len() <= 256 {
            wkt.clone()
        } else {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            wkt.hash(&mut h);
            format!("#{:016x}:{}", h.finish(), wkt.len())
        };
        let mut signature = format!("area={area_key}&rel={}", rel.name());
        if rel == Rel::DWithin {
            signature.push_str(&format!("&dist={dist:?}"));
        }
        let test = AreaTest {
            function: match rel {
                Rel::DWithin => format!("{GEOF}distance"),
                _ => format!("{GEOF}{}", rel.function()),
            },
            dist: (rel == Rel::DWithin).then_some(dist),
            disjoint: rel == Rel::Disjoint,
            wkt: wkt.clone(),
            window: window.clone(),
        };
        AreaFilter {
            sparql,
            signature,
            test: Some(test),
        }
    }

    /// The metres from a geometry `w` (a variable, as SPARQL text) to the area, as SPARQL.
    pub(crate) fn distance_from(&self, w: &str) -> String {
        let area = Literal::new_typed_literal(&self.wkt, NamedNode::new_unchecked(WKT));
        format!("<{GEOF}distance>({w}, {area}, <{METRE}>)")
    }

    /// Whether the area keeps resources that have no geometry in it (`disjoint`): a reader that
    /// does not bind the geometries then asks for one itself.
    pub(crate) fn is_disjoint(&self) -> bool {
        self.rel == Rel::Disjoint
    }
}

/// What an `area=layer:{id}` filters: the features of `collection`, among `layers`, within
/// `window` when it is a tile's.
struct LayerArea<'a> {
    collection: &'a Collection,
    layers: &'a [Collection],
    window: Option<&'a str>,
}

/// `area=layer:{id}`: the features of `collection` with a geometry in relation `rel` to one of
/// the features of collection `id` (with its own filters), other than themselves. The two
/// geometries meet in a spatial join, which the spatial index answers. The matching features
/// are worked out once for the query, never per feature (`disjoint` takes them away with
/// MINUS); in a tile, only those in its window, against all of the other layer's.
#[allow(clippy::too_many_arguments)]
fn layer_filter(
    entry: &Entry,
    view: &View,
    on: &LayerArea<'_>,
    id: &str,
    rel: Rel,
    dist: f64,
    params: &Params,
    timeout: Option<Duration>,
) -> Result<AreaFilter, HttpError> {
    let collection = on.collection;
    let other = on
        .layers
        .iter()
        .find(|c| c.id == id)
        .ok_or_else(|| HttpError::bad_request(format!("area=layer:{id}: no such layer")))?;
    let (chosen, chosen_key) = crate::tiles::layer_selection(other, params)?;
    let test = match rel {
        Rel::DWithin => format!("<{GEOF}distance>(?areaW, ?areaBW, <{METRE}>) <= {dist:?}"),
        _ => format!("<{GEOF}{}>(?areaW, ?areaBW)", rel.function()),
    };
    // In a tile: its own features only. The other layer is not narrowed to the window: a
    // feature drawn in the tile may reach beyond it and meet one of theirs far outside.
    let my_ways = match on.window {
        Some(window) => collection.geometry.near(entry, view, "?f", window),
        None => collection.geometry.clone(),
    };
    let mine = my_ways.pattern("?f", "?areaW");
    let theirs = other.geometry.pattern("?areaB", "?areaBW");
    let mut signature = format!("area={LAYER}{id}?{chosen_key}&rel={}", rel.name());
    if rel == Rel::DWithin {
        signature.push_str(&format!("&dist={dist:?}"));
    }
    // The other layer's features, where `?f` is theirs (their filters are over `?f`).
    let their_features = format!(
        "SELECT DISTINCT (?f AS ?areaB) WHERE {{ {} {chosen} }}",
        other.members("?f")
    );
    // Joined here, by boxes, with the exact test on the pairs whose boxes meet (#877).
    // Each way on its own, the members only (a geometry path also leads from the nodes on
    // the way).
    let join = Join {
        mine: my_ways
            .each("?f", "?areaW")
            .iter()
            .map(|way| {
                format!(
                    "SELECT ?f ?areaW WHERE {{ {} {way} }}",
                    collection.members("?f")
                )
            })
            .collect(),
        theirs: other
            .geometry
            .each("?areaB", "?areaBW")
            .iter()
            .map(|way| format!("SELECT ?areaB ?areaBW WHERE {{ {{ {their_features} }} {way} }}"))
            .collect(),
        rel,
        dist,
    };
    if let Some(matched) = join.matching(entry, view, timeout)? {
        let sparql = match rel {
            Rel::Disjoint => format!(" MINUS {{ {matched} }}"),
            _ => format!(" {matched}"),
        };
        return Ok(AreaFilter {
            sparql,
            signature,
            test: None,
        });
    }
    // Too many features to hold, or blank nodes: the join in SPARQL. Their geometries
    // outside the sub-select, for the spatial join.
    let pairs = format!(
        "{{ SELECT DISTINCT (?f AS ?areaB) WHERE {{ {} {chosen} }} }} {theirs} {mine} \
         FILTER(?f != ?areaB && {test})",
        other.members("?f"),
    );
    let sparql = match rel {
        Rel::Disjoint => format!(" MINUS {{ SELECT DISTINCT ?f WHERE {{ {pairs} }} }}"),
        _ => format!(" {{ SELECT DISTINCT ?f WHERE {{ {pairs} }} }}"),
    };
    Ok(AreaFilter {
        sparql,
        signature,
        test: None,
    })
}

/// Most features (geometries) a side of a [`Join`] reads; past it the join runs in SPARQL.
const MAX_JOINED: usize = 500_000;
/// Most matching features a [`Join`] lists in its `VALUES`; past it the join runs in SPARQL.
const MAX_MATCHED: usize = 200_000;
/// Most bytes of terms a side of a [`Join`] holds, at most half of the request's query memory;
/// past it the join runs in SPARQL.
const MAX_SIDE_BYTES: usize = 256 << 20;
/// What a geometry read takes besides its terms' text: the terms and its box.
const PLACED_BYTES: usize = std::mem::size_of::<Placed>();
/// How many exact tests a [`Join`] makes between looks at its deadline.
const TESTS_PER_CHECK: u32 = 1024;
/// How many joins [`Join::matching`] keeps, the last used first.
const KEPT_JOINS: usize = 32;
/// The bytes of `VALUES` the kept joins may hold together.
const KEPT_BYTES: usize = 64 << 20;

/// The features of a collection with a geometry in a relation to one of another layer's
/// (`area=layer:…`), worked out here rather than in one SPARQL spatial join (#877): both
/// sides' geometries are read (the tile's window bounds this side's), the other layer's
/// boxes (widened by `dist`) go into a grid, and the exact test (`geof:distance` or
/// `geof:sf…`, as the SPARQL would ask) runs only on the pairs whose boxes meet. A spatial
/// join whose geometry patterns have paths or alternatives tested every pair instead.
struct Join {
    /// `SELECT ?f ?areaW`: this collection's features and geometries, a query per way to
    /// them ([`crate::geometry_ways::Ways::each`]).
    mine: Vec<String>,
    /// `SELECT ?areaB ?areaBW`: the other layer's.
    theirs: Vec<String>,
    rel: Rel,
    dist: f64,
}

/// A feature's geometry: the feature, the literal, its CRS84 box (widened, for theirs).
type Placed = (Term, Term, geo::Rect<f64>);

impl Join {
    /// `VALUES ?f { … }` of the matching features, or `None` when a side has more than
    /// [`MAX_JOINED`] geometries, more than [`MAX_MATCHED`] match, or a feature is a blank
    /// node (which `VALUES` cannot name). Kept for the store's version and the caller's view,
    /// since a map's tiles and facets ask for the same join again and again.
    fn matching(
        &self,
        entry: &Entry,
        view: &View,
        timeout: Option<Duration>,
    ) -> Result<Option<std::sync::Arc<String>>, HttpError> {
        use std::hash::{Hash, Hasher};
        let generation = match entry.engine.store() {
            tripletrail::store::Dataset::TripleTrail(store) => Some(store.generation()),
            _ => None,
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            entry.id,
            generation,
            view.fingerprint(),
            &self.mine,
            &self.theirs,
        )
            .hash(&mut h);
        (self.rel.name(), self.dist.to_bits()).hash(&mut h);
        let key = h.finish();
        if generation.is_some()
            && let Some(found) = kept().lock().unwrap_or_else(|e| e.into_inner()).get(key)
        {
            return Ok(Some(found));
        }
        let Some(matched) = self.compute(entry, view, timeout)? else {
            return Ok(None);
        };
        let matched = std::sync::Arc::new(matched);
        if generation.is_some() {
            kept()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .put(key, std::sync::Arc::clone(&matched));
        }
        Ok(Some(matched))
    }

    /// Within `timeout`, else `503` as the SPARQL join would.
    fn compute(
        &self,
        entry: &Entry,
        view: &View,
        timeout: Option<Duration>,
    ) -> Result<Option<String>, HttpError> {
        let deadline = timeout.map(|t| std::time::Instant::now() + t);
        let left = || -> Result<Option<Duration>, HttpError> {
            match deadline.map(|d| d.checked_duration_since(std::time::Instant::now())) {
                None => Ok(None),
                Some(Some(left)) if !left.is_zero() => Ok(Some(left)),
                Some(_) => Err(HttpError(503, crate::TIMED_OUT.to_owned())),
            }
        };
        // Of one exact test: the sides are read by then.
        let memory = view
            .query_memory
            .filter(|&b| b > 0)
            .map(|b| usize::try_from(b).unwrap_or(usize::MAX))
            .or_else(tripletrail::store::memory_limit);
        // The two sides are read at once, each with half of the request's query memory, and
        // each holds at most that much (or [`MAX_SIDE_BYTES`]) of terms.
        let view = view.share(2);
        let side_bytes = view
            .query_memory
            .filter(|&b| b > 0)
            .map_or(MAX_SIDE_BYTES, |b| {
                usize::try_from(b).unwrap_or(usize::MAX).min(MAX_SIDE_BYTES)
            });
        let view = &view;
        // A feature takes the geometries of the first way that gives it any, as
        // `Ways::pattern` reads them.
        let read = |queries: &[String], widen: f64| -> Result<Option<Vec<Placed>>, HttpError> {
            let mut placed = Vec::new();
            let mut bytes = 0;
            let mut earlier: std::collections::HashSet<Term> = std::collections::HashSet::new();
            for query in queries {
                let rows = run(
                    entry,
                    &format!("{query} LIMIT {}", MAX_JOINED + 1),
                    left()?,
                    view,
                )?;
                let mut this_way = Vec::new();
                for row in rows {
                    let mut row = row.into_iter();
                    let (Some(Some(f)), Some(Some(w))) = (row.next(), row.next()) else {
                        continue;
                    };
                    if !matches!(f, Term::NamedNode(_)) {
                        return Ok(None);
                    }
                    if earlier.contains(&f) {
                        continue;
                    }
                    this_way.push(f.clone());
                    // A geometry with no box (empty, or not read) meets nothing.
                    let Some(r) = crate::lon_lat::lon_lat_of(&w).and_then(|g| g.bounding_rect())
                    else {
                        continue;
                    };
                    bytes += term_bytes(&f) + term_bytes(&w) + PLACED_BYTES;
                    let r = if self.rel == Rel::DWithin && r.width() > 180.0 {
                        widened(r, 1.0)
                    } else {
                        widened(r, widen)
                    };
                    placed.push((f, w, r));
                    if placed.len() > MAX_JOINED || bytes > side_bytes {
                        return Ok(None);
                    }
                }
                earlier.extend(this_way);
            }
            Ok(Some(placed))
        };
        let widen = if self.rel == Rel::DWithin {
            self.dist
        } else {
            0.0
        };
        // Both sides at once.
        let (theirs, mine) = std::thread::scope(|scope| {
            let theirs = scope.spawn(|| read(&self.theirs, widen));
            let mine = read(&self.mine, 0.0);
            (
                theirs
                    .join()
                    .unwrap_or_else(|e| std::panic::resume_unwind(e)),
                mine,
            )
        });
        let (Some(theirs), Some(mine)) = (theirs?, mine?) else {
            return Ok(None);
        };
        let grid = Grid::new(&theirs);
        let metre: Term = NamedNode::new_unchecked(METRE).into();
        let (function, limit) = match self.rel {
            Rel::DWithin => (format!("{GEOF}distance"), Some(self.dist)),
            rel => (format!("{GEOF}{}", rel.function()), None),
        };
        let test = tripletrail::geo::function(&function)
            .ok_or_else(|| HttpError(500, format!("no function {function}")))?;
        let holds = |a: &Term, b: &Term| -> bool {
            match limit {
                Some(d) => test(&[a.clone(), b.clone(), metre.clone()])
                    .and_then(|t| match t {
                        Term::Literal(l) => l.value().parse::<f64>().ok(),
                        _ => None,
                    })
                    .is_some_and(|m| m <= d),
                None => matches!(test(&[a.clone(), b.clone()]),
                    Some(Term::Literal(l)) if l.value() == "true"),
            }
        };
        let limits = limits(deadline, memory);
        let mut matched: Vec<&Term> = Vec::new();
        let mut done: std::collections::HashSet<&Term> = std::collections::HashSet::new();
        let mut candidates = Vec::new();
        // Exact tests since the deadline was last looked at.
        let mut tested = 0u32;
        let mut timed_out = None;
        for (f, w, r) in &mine {
            if done.contains(f) {
                continue;
            }
            grid.candidates(r, &mut candidates);
            if candidates.iter().any(|&i| {
                let (b, bw, br) = &theirs[i];
                if b == f || !boxes_meet(r, br) {
                    return false;
                }
                tested += 1;
                if tested >= TESTS_PER_CHECK {
                    tested = 0;
                    if let Err(e) = left() {
                        timed_out = Some(e);
                        return true;
                    }
                }
                limits.run(|| holds(w, bw)).unwrap_or_else(|| {
                    timed_out = Some(if limits.over_memory() {
                        over_memory(memory)
                    } else {
                        HttpError(503, crate::TIMED_OUT.to_owned())
                    });
                    true
                })
            }) {
                if let Some(e) = timed_out {
                    return Err(e);
                }
                done.insert(f);
                matched.push(f);
                if matched.len() > MAX_MATCHED {
                    return Ok(None);
                }
            }
        }
        let mut values = String::from("VALUES ?f {");
        for f in matched {
            values.push(' ');
            values.push_str(&f.to_string());
        }
        values.push_str(" }");
        Ok(Some(values))
    }
}

/// What an exact test of two geometries keeps to outside a query.
pub(crate) fn limits(
    deadline: Option<std::time::Instant>,
    memory: Option<usize>,
) -> tripletrail::geo::Limits {
    let past = move |d| -> tripletrail::geo::cancel::Check {
        std::sync::Arc::new(move || std::time::Instant::now() >= d)
    };
    tripletrail::geo::Limits::new(deadline.map(past), memory)
}

/// The answer of a test past `memory`, as of a query with it.
pub(crate) fn over_memory(memory: Option<usize>) -> HttpError {
    use tripletrail::oxigraph::sparql::QueryEvaluationError::MemoryLimit;
    HttpError(503, MemoryLimit(memory.unwrap_or(usize::MAX)).to_string())
}

/// The bytes of a term's text.
fn term_bytes(term: &Term) -> usize {
    match term {
        Term::NamedNode(n) => n.as_str().len(),
        Term::Literal(l) => l.value().len() + l.datatype().as_str().len(),
        other => other.to_string().len(),
    }
}

fn boxes_meet(a: &geo::Rect<f64>, b: &geo::Rect<f64>) -> bool {
    a.min().x <= b.max().x
        && b.min().x <= a.max().x
        && a.min().y <= b.max().y
        && b.min().y <= a.max().y
}

/// `r` widened by `metres` on every side, a little more than the metres, and 1% more for
/// projected CRSs whose metres are a little short of the ground's.
fn widened(r: geo::Rect<f64>, metres: f64) -> geo::Rect<f64> {
    if metres <= 0.0 {
        return r;
    }
    let ((mut x1, mut x2), (y1, y2)) = grown_by(&r, metres);
    if x1 < -180.0 || x2 > 180.0 {
        // What is near over the antimeridian is at the other end.
        (x1, x2) = (-180.0, 180.0);
    }
    geo::Rect::new(geo::coord! { x: x1, y: y1 }, geo::coord! { x: x2, y: y2 })
}

/// The longitudes and latitudes `r` reaches when it grows by `metres`: longitudes past the
/// antimeridian too, and all of them when `r` is wider than half the world (in metres it may be
/// a narrow one across the antimeridian).
fn grown_by(r: &geo::Rect<f64>, metres: f64) -> ((f64, f64), (f64, f64)) {
    let metres = metres * 1.01;
    let dy = metres / 110_000.0;
    let (y1, y2) = ((r.min().y - dy).max(-90.0), (r.max().y + dy).min(90.0));
    let widest = y1.abs().max(y2.abs());
    let dx = if widest >= 89.0 || r.width() > 180.0 {
        360.0
    } else {
        metres / (110_000.0 * widest.to_radians().cos())
    };
    ((r.min().x - dx, r.max().x + dx), (y1, y2))
}

/// `r` grown by `metres` as [`widened`], and what of it is across the antimeridian.
pub(crate) fn grown(r: geo::Rect<f64>, metres: f64) -> [Option<geo::Rect<f64>>; 2] {
    if metres <= 0.0 {
        return [Some(r), None];
    }
    let ((x1, x2), (y1, y2)) = grown_by(&r, metres);
    let part = |a: f64, b: f64| {
        Some(geo::Rect::new(
            geo::coord! { x: a.max(-180.0), y: y1 },
            geo::coord! { x: b.min(180.0), y: y2 },
        ))
    };
    let across = match (x1 < -180.0, x2 > 180.0) {
        // All the way round.
        (true, true) => return [part(-180.0, 180.0), None],
        (true, false) => part(x1 + 360.0, 180.0),
        (false, true) => part(-180.0, x2 - 360.0),
        (false, false) => None,
    };
    [part(x1, x2), across]
}

/// The other layer's boxes in a grid of cells, each box in the cells it covers; a box over
/// too many cells goes in a list every lookup reads.
struct Grid {
    origin: (f64, f64),
    cell: f64,
    cells: std::collections::HashMap<(i64, i64), Vec<usize>>,
    wide: Vec<usize>,
}

impl Grid {
    /// Most cells a box goes in; a wider one is in [`Grid::wide`].
    const MAX_CELLS: i64 = 64;

    fn new(placed: &[Placed]) -> Self {
        // A cell about as wide as the median box, at least about 100 m.
        let mut sizes: Vec<f64> = placed
            .iter()
            .map(|(_, _, r)| r.width().max(r.height()))
            .collect();
        sizes.sort_by(f64::total_cmp);
        let cell = sizes
            .get(sizes.len() / 2)
            .copied()
            .unwrap_or(1.0)
            .max(0.001);
        let mut grid = Self {
            origin: (-180.0, -90.0),
            cell,
            cells: std::collections::HashMap::new(),
            wide: Vec::new(),
        };
        for (i, (_, _, r)) in placed.iter().enumerate() {
            let ((x1, y1), (x2, y2)) = grid.span(r);
            if (x2 - x1 + 1) * (y2 - y1 + 1) > Self::MAX_CELLS {
                grid.wide.push(i);
                continue;
            }
            for x in x1..=x2 {
                for y in y1..=y2 {
                    grid.cells.entry((x, y)).or_default().push(i);
                }
            }
        }
        grid
    }

    fn span(&self, r: &geo::Rect<f64>) -> ((i64, i64), (i64, i64)) {
        let at = |v: f64, o: f64| ((v - o) / self.cell).floor() as i64;
        (
            (at(r.min().x, self.origin.0), at(r.min().y, self.origin.1)),
            (at(r.max().x, self.origin.0), at(r.max().y, self.origin.1)),
        )
    }

    /// The boxes that may meet `r` (with repeats), into `out`.
    fn candidates(&self, r: &geo::Rect<f64>, out: &mut Vec<usize>) {
        out.clear();
        out.extend_from_slice(&self.wide);
        let ((x1, y1), (x2, y2)) = self.span(r);
        if (x2 - x1 + 1) * (y2 - y1 + 1) > Self::MAX_CELLS * Self::MAX_CELLS {
            // A box over most of the grid: every box.
            out.extend(self.cells.values().flatten().copied());
        } else {
            for x in x1..=x2 {
                for y in y1..=y2 {
                    if let Some(c) = self.cells.get(&(x, y)) {
                        out.extend_from_slice(c);
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
    }
}

/// The joins kept: the last used first.
struct Kept {
    joins: std::collections::VecDeque<(u64, std::sync::Arc<String>)>,
}

impl Kept {
    fn get(&mut self, key: u64) -> Option<std::sync::Arc<String>> {
        let at = self.joins.iter().position(|(k, _)| *k == key)?;
        let found = self.joins.remove(at)?;
        let values = std::sync::Arc::clone(&found.1);
        self.joins.push_front(found);
        Some(values)
    }

    fn put(&mut self, key: u64, values: std::sync::Arc<String>) {
        self.joins.retain(|(k, _)| *k != key);
        self.joins.push_front((key, values));
        while self.joins.len() > KEPT_JOINS
            || (self.joins.len() > 1
                && self.joins.iter().map(|(_, v)| v.len()).sum::<usize>() > KEPT_BYTES)
        {
            self.joins.pop_back();
        }
    }
}

fn kept() -> &'static std::sync::Mutex<Kept> {
    static KEPT: std::sync::OnceLock<std::sync::Mutex<Kept>> = std::sync::OnceLock::new();
    KEPT.get_or_init(|| {
        std::sync::Mutex::new(Kept {
            joins: std::collections::VecDeque::new(),
        })
    })
}

/// The area as a CRS84 geometry: WKT, or the geometry of the resource an IRI names.
fn area_geometry(entry: &Entry, view: &View, area: &str) -> Result<geo::Geometry<f64>, HttpError> {
    let is_iri = ["http://", "https://", "urn:"].iter().any(|p| {
        area.get(..p.len())
            .is_some_and(|a| a.eq_ignore_ascii_case(p))
    });
    if !is_iri {
        if area.len() > MAX_WKT {
            return Err(HttpError::bad_request(format!(
                "An area of more than {MAX_WKT} bytes of WKT"
            )));
        }
        return crate::lon_lat::lon_lat_of(
            &Literal::new_typed_literal(area, NamedNode::new_unchecked(WKT)).into(),
        )
        // The Search page knows this message (ui/tools/builder.js).
        .ok_or_else(|| HttpError::bad_request(format!("area: not a WKT geometry: {area}")));
    }
    let iri =
        NamedNode::new(area).map_err(|e| HttpError::bad_request(format!("area {area}: {e}")))?;
    let rows = run(
        entry,
        &format!(
            "SELECT DISTINCT ?w WHERE {{ {{ {iri} <{GEO}asWKT> ?w }} UNION \
             {{ {iri} <{GEO}hasGeometry>/<{GEO}asWKT> ?w }} }} LIMIT 100"
        ),
        Some(LOOKUP),
        view,
    )?;
    let mut parts: Vec<geo::Geometry<f64>> = rows
        .into_iter()
        .filter_map(|row| row.into_iter().next().flatten())
        .filter_map(|w| crate::lon_lat::lon_lat_of(&w))
        .collect();
    match parts.len() {
        // The Search page knows a place that is gone by this message (ui/tools/search-where.js).
        0 => Err(HttpError::bad_request(format!(
            "area {area}: no geometry of it to read"
        ))),
        1 => Ok(parts.swap_remove(0)),
        _ => Ok(geo::Geometry::GeometryCollection(geo::GeometryCollection(
            parts,
        ))),
    }
}

/// The resources of `iris` with a geometry of their own that `view` reads, as [`area_geometry`]
/// looks for it: those an `area` can name.
pub(crate) fn with_geometry(
    entry: &Entry,
    view: &View,
    iris: &[&NamedNode],
    timeout: Option<Duration>,
) -> Result<HashSet<NamedNode>, HttpError> {
    if iris.is_empty() {
        return Ok(HashSet::new());
    }
    let values: String = iris.iter().map(|iri| format!("{iri} ")).collect();
    let rows = run(
        entry,
        &format!(
            "SELECT DISTINCT ?f WHERE {{ VALUES ?f {{ {values}}} \
             {{ ?f <{GEO}asWKT> ?w }} UNION {{ ?f <{GEO}hasGeometry>/<{GEO}asWKT> ?w }} }}"
        ),
        timeout,
        view,
    )?;
    Ok(rows
        .into_iter()
        .filter_map(|row| match row.into_iter().next().flatten() {
            Some(Term::NamedNode(f)) => Some(f),
            _ => None,
        })
        .collect())
}

/// The box of `g` widened by `metres` on every side, as CRS84 WKT: a little wider than the
/// metres, never narrower, so no feature within them is left out.
fn widened_box(g: &geo::Geometry<f64>, metres: f64) -> String {
    let Some(r) = g.bounding_rect() else {
        return "POLYGON EMPTY".to_owned();
    };
    let ((x1, y1), (x2, y2)) = {
        let r = widened(r, metres);
        (r.min().x_y(), r.max().x_y())
    };
    format!("POLYGON(({x1} {y1}, {x2} {y1}, {x2} {y2}, {x1} {y2}, {x1} {y1}))")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relations_parse() {
        assert_eq!(Rel::parse("").unwrap(), Rel::Intersects);
        assert_eq!(Rel::parse(" DWithin ").unwrap(), Rel::DWithin);
        assert!(Rel::parse("near").is_err());
    }

    #[test]
    fn a_box_at_the_antimeridian_reaches_the_other_side() {
        let across = |west: f64, east: f64| {
            let r = widened(geo::Rect::new((west, 10.0), (east, 11.0)), 1000.0);
            (r.min().x, r.max().x) == (-180.0, 180.0)
        };
        assert!(across(179.0, 179.999));
        assert!(across(-179.9, 179.9));
        assert!(!across(-80.0, 80.0));
    }

    #[test]
    fn a_widened_box_holds_the_distance() {
        let p = geo::Geometry::Point(geo::Point::new(10.0, 60.0));
        let wkt = widened_box(&p, 1000.0);
        let g = crate::lon_lat::lon_lat_of(
            &Literal::new_typed_literal(wkt, NamedNode::new_unchecked(WKT)).into(),
        )
        .unwrap();
        let r = g.bounding_rect().unwrap();
        // 1 km is about 0.009° of latitude and 0.018° of longitude at 60° N.
        assert!(
            r.max().y - 60.0 >= 0.009 && r.max().y - 60.0 < 0.01,
            "{r:?}"
        );
        assert!(
            r.max().x - 10.0 >= 0.0179 && r.max().x - 10.0 < 0.0185,
            "{r:?}"
        );
    }
}
