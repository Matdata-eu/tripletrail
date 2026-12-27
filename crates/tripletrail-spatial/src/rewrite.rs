use crate::cost::{self, Estimator};
use crate::graphs::joins_out_of_graphs;
use crate::index::{IndexedPredicates, Search, SpatialIndex};
use crate::sweep;
use geo::BoundingRect;
use oxigraph::model::{Literal, NamedNode, Term};
use oxigraph::sparql::Variable;
use rstar::AABB;
use spargebra::Query;
use spargebra::algebra::{Expression, Function, GraphPattern};
use spargebra::term::{GroundTerm, NamedNodePattern, TermPattern, TriplePattern};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tripletrail_geo::{
    Crs, FastBuildHasher, GEOF, Geom, GeomPredicate, Limits, ST, cancel::Check, geom_predicate,
    is_supported_crs, mixed_crs_notes, parse_wkt_literal, strict_crs,
};
use tripletrail_store::{IdRows, TermId};

const GEO: &str = "http://www.opengis.net/ont/geosparql#";
const AS_WKT: &str = "http://www.opengis.net/ont/geosparql#asWKT";
const PROV: &str = "http://www.w3.org/ns/prov#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
const UOM: &str = "http://www.opengis.net/def/uom/OGC/1.0/";
/// Fewest metres in a degree of latitude, so margins derived from it never fall short.
const METRES_PER_DEGREE: f64 = 110_000.0;
/// Half the equator in metres: how far Mercator reaches on each side of its middle, a little less.
const HALF_EQUATOR: f64 = 20_037_000.0;

/// A join whose sides cannot be evaluated separately is answered from all pairs of indexed
/// geometries. Probing the R-tree with each of them (the fixed rules) gives up beyond this many
/// candidate pairs and leaves the join to the evaluator.
const MAX_GLOBAL_PAIRS: usize = 2_000_000;
/// The sweep-line join answers such a join in time, so only memory bounds it: it gives up
/// beyond this many result pairs, each a row of the `VALUES` block (a block of 3.4 million
/// pairs of short lines took 3.4 GB at peak, evaluation included).
const MAX_SWEEP_PAIRS: usize = 5_000_000;
/// Term ids a join on ids hands to the evaluation at most (8 bytes each): beyond, the join
/// is done the usual way.
const MAX_TABLE_IDS: usize = 128 << 20;

/// GeoSPARQL properties computed from a spatial object's geometry when the data does not
/// assert them (local name, then the `geof:` function that computes the value).
const VIRTUAL: [(&str, &str); 13] = [
    ("hasMetricLength", "metricLength"),
    ("hasLength", "length"),
    ("hasMetricArea", "metricArea"),
    ("hasArea", "area"),
    ("hasMetricPerimeterLength", "metricPerimeter"),
    ("hasPerimeterLength", "perimeter"),
    ("hasMetricSize", "metricSize"),
    ("hasSize", "size"),
    ("dimension", "dimension"),
    ("coordinateDimension", "coordinateDimension"),
    ("spatialDimension", "spatialDimension"),
    ("isEmpty", "isEmpty"),
    ("isSimple", "isSimple"),
];

/// GeoSPARQL relations that only hold between geometries that touch, by local name. These
/// can be answered from the index (disjointness relations cannot).
const RELATIONS: [&str; 23] = [
    "sfEquals",
    "sfIntersects",
    "sfTouches",
    "sfCrosses",
    "sfWithin",
    "sfContains",
    "sfOverlaps",
    "ehEquals",
    "ehMeet",
    "ehOverlap",
    "ehCovers",
    "ehCoveredBy",
    "ehInside",
    "ehContains",
    "rcc8eq",
    "rcc8ec",
    "rcc8po",
    "rcc8tppi",
    "rcc8tpp",
    "rcc8ntpp",
    "rcc8ntppi",
    // Listed for the triple forms; their functions are never indexable.
    "sfDisjoint",
    "ehDisjoint",
];
const NOT_INDEXABLE: [&str; 3] = ["sfDisjoint", "ehDisjoint", "rcc8dc"];
const ST_RELATIONS: [&str; 10] = [
    "ST_Equals",
    "ST_Intersects",
    "ST_Touches",
    "ST_Crosses",
    "ST_Within",
    "ST_Contains",
    "ST_Overlaps",
    "ST_Covers",
    "ST_CoveredBy",
    "ST_EnvelopesIntersect",
];

/// The rows of a join side on term ids (see [`SpatialContext::side_ids`]).
pub struct IdSide {
    /// The side's variables, one per column of `rows`.
    pub variables: Vec<Variable>,
    pub rows: IdRows,
    /// The column of the geometry variable.
    pub geometry: usize,
    /// The distinct geometries of that column with their bounding boxes, sorted by id
    /// (values that are not geometries, or empty ones, left out: they meet nothing).
    pub geometries: Vec<SideGeometry>,
    /// Parses a geometry of the side, by id. The join parses only the geometries whose
    /// boxes meet one of the other side (#754): reading every polygon of a large side, the
    /// landuse areas of Europe say, takes more memory and time than the store has.
    pub load: Arc<dyn Fn(TermId) -> Option<Arc<Geom>> + Send + Sync>,
    /// Parses a geometry of the side without keeping it (the store's cache is left as it
    /// is). The join reads the larger side so, once per geometry and in id order (#2).
    pub read: Arc<dyn Fn(TermId) -> Option<Arc<Geom>> + Send + Sync>,
}

/// A geometry of an [`IdSide`]: its id, CRS and bounding box (west, south, east, north).
pub struct SideGeometry {
    pub id: TermId,
    pub crs: Crs,
    pub bbox: [f64; 4],
    /// For a projected geometry, its box in the lon/lat frame as the store saved it (#669,
    /// decision record 0011), if it did: a join across CRSs sweeps it there with no
    /// transform.
    pub frame: Option<[f64; 4]>,
}

/// A geometry of a join side kept for the sweep: its place in the side's `geometries`, and
/// its parsed geometry once a test needs it.
struct Lazy<'s> {
    at: u32,
    geometry: &'s SideGeometry,
    parsed: std::sync::OnceLock<Option<Arc<Geom>>>,
}

impl Lazy<'_> {
    fn geom(&self, load: &(dyn Fn(TermId) -> Option<Arc<Geom>> + Send + Sync)) -> Option<&Geom> {
        self.parsed
            .get_or_init(|| load(self.geometry.id))
            .as_deref()
    }
}

/// What the rewrite needs from the store.
pub trait SpatialContext: Sync {
    /// The spatial index; called at most once per query, and only if the query needs it.
    fn index(&self) -> Option<Arc<SpatialIndex>>;
    /// The predicates whose geometries the index holds (or will hold once built), when the
    /// context knows them without the index: a join on term ids then doesn't wait for the
    /// index (#754), which takes minutes to build over hundreds of millions of geometries.
    fn indexed_predicates(&self) -> Option<IndexedPredicates> {
        None
    }
    /// Whether any triple has this predicate (asserted relations must still be found).
    fn has_predicate(&self, iri: &str) -> bool;
    /// The distinct values `var` takes in `pattern`, evaluated on the default graph, or `None`
    /// if that fails.
    fn values_of(&self, pattern: &GraphPattern, var: &Variable) -> Option<Vec<Term>>;
    /// Every solution of `pattern` (not made distinct) over `variables`, evaluated on the
    /// default graph, or `None` if that fails or the context does not offer it (the default).
    /// A join then binds its sides from these rows instead of looking each pair up again.
    fn rows_of(
        &self,
        pattern: &GraphPattern,
        variables: &[Variable],
    ) -> Option<Vec<Vec<Option<Term>>>> {
        let _ = (pattern, variables);
        None
    }
    /// The rows of a join side on term ids, evaluated on the default graph: `None` (the
    /// default) if the context does not offer it or `pattern` is not a plain basic graph
    /// pattern, maybe under a `FILTER` of its own variables that the context may apply or
    /// leave to the query's (#784). A join with both sides given so is computed on ids and handed to the
    /// evaluation as a table (see [`Self::table`]).
    fn side_ids(&self, pattern: &GraphPattern, var: &Variable) -> Option<IdSide> {
        let _ = (pattern, var);
        None
    }
    /// [`Self::side_ids`] handed to `each` in parts of about `bytes` each (rows and boxes),
    /// so that a join holds one part of a large side at a time (#811); `bytes` is
    /// `usize::MAX` for the whole side at once. `each` returns false to stop: `Some(false)`
    /// then, `Some(true)` once every part was handed over, `None` as [`Self::side_ids`]
    /// gives none. The default reads the side whole.
    fn side_ids_each(
        &self,
        pattern: &GraphPattern,
        var: &Variable,
        bytes: usize,
        each: &mut dyn FnMut(IdSide) -> bool,
    ) -> Option<bool> {
        let _ = bytes;
        Some(each(self.side_ids(pattern, var)?))
    }
    /// The memory in bytes one query may hold (the server's `--query-memory`), which a join
    /// on term ids keeps its sides, boxes and result table within (#811): past it the query
    /// fails with the memory error. `None` (the default): no limit.
    fn query_memory(&self) -> Option<usize> {
        None
    }
    /// A pattern that reads `rows` (one column per variable) in the evaluation of the query
    /// being rewritten, or `None` (the default) if the context does not offer it.
    fn table(&self, variables: &[Variable], rows: IdRows) -> Option<GraphPattern> {
        let _ = (variables, rows);
        None
    }
    /// [`Self::table`] with one more column, `terms` (one per row), read by the last of
    /// `variables`: values the rewrite computed (the distances a join measured, #1016), which
    /// the evaluation gives ids as it does its own. `None` (the default) if the context does
    /// not offer it, which [`Self::takes_terms`] then says.
    fn table_with_terms(
        &self,
        variables: &[Variable],
        rows: IdRows,
        terms: Vec<Term>,
    ) -> Option<GraphPattern> {
        let _ = (variables, rows, terms);
        None
    }
    /// Whether [`Self::table_with_terms`] makes tables (false, the default, if not).
    fn takes_terms(&self) -> bool {
        false
    }
    /// About how many triples match `pattern` (its variables and blank nodes match anything),
    /// in the default graph or, with `all_graphs`, in any graph. Must be cheap: it is asked
    /// while planning. `None` (the default) turns the cost model off: the rewrite then makes
    /// its choices by fixed rules.
    fn estimate(&self, pattern: &TriplePattern, all_graphs: bool) -> Option<f64> {
        let _ = (pattern, all_graphs);
        None
    }
    /// About how many rows the join of `triples` gives, following each join through the
    /// matches per value of the triple it reaches (`?v ex:country ?c . ?o ex:vendor ?v` has a
    /// row per offer, not per vendor). Must be cheap. `None` (the default): the cost model
    /// takes the smallest triple's matches.
    fn estimate_join(&self, triples: &[TriplePattern], all_graphs: bool) -> Option<f64> {
        let _ = (triples, all_graphs);
        None
    }
    /// Whether the cost model may answer a join of two large sides with the sweep-line join
    /// (the default) rather than by probing the index once per geometry of one side.
    fn sweep_join(&self) -> bool {
        true
    }
    /// The parsed geometry of a geometry literal. The default parses it (through the parse
    /// cache); a store that keeps its geometries parsed answers from them.
    fn geometry(&self, literal: &Literal) -> Option<Arc<Geom>> {
        parse_wkt_literal(&Term::Literal(literal.clone()))
    }
    /// Whether the query was cancelled (a timeout): the rewrite then stops looking for
    /// candidates and leaves the rest of the query as it is, for the evaluation to fail.
    /// Checked between candidate tests, so it must be cheap.
    fn cancelled(&self) -> bool {
        false
    }
    /// [`SpatialContext::cancelled`] for the test of one pair of geometries, which can take
    /// long when both are large. `None` (the default): such a test runs to its end.
    fn cancel_check(&self) -> Option<Check> {
        None
    }
    /// How many objects of `predicate` are not geometry literals, if known (cached by the
    /// store side; `None`, the default, if not). The nearest-neighbour path takes geometries
    /// bound through a predicate other than `geo:asWKT` only when this is `Some(0)`: other
    /// values have an error distance and sort first, but are not in the index.
    fn non_geometry_objects(&self, predicate: &str) -> Option<usize> {
        let _ = predicate;
        None
    }
}

/// A choice the cost model made, with the estimates it was made from (see
/// [`RewriteStats::decisions`]).
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// A test of `var` against a constant geometry: its candidates were put in a `VALUES`
    /// block (`inject`), or left to the FILTER because the index would return more of them
    /// than the rest of the pattern has rows for `var`.
    Constant {
        var: Variable,
        /// Estimated index candidates (bounding boxes meeting the test's envelope).
        candidates: usize,
        /// Estimated rows of the operands that bind `var`.
        rows: f64,
        inject: bool,
    },
    /// A test between two variables: the geometries `probe` takes were looked up in the
    /// index. With `by_estimate` the probe side was chosen from the estimates and only it was
    /// evaluated; otherwise both sides were evaluated and compared.
    Join {
        a: Variable,
        b: Variable,
        /// Estimated (or, after a constant test, exact) geometries of each side.
        rows_a: Option<f64>,
        rows_b: Option<f64>,
        probe: Variable,
        by_estimate: bool,
        /// Sides evaluated to find the probe geometries.
        evaluated: usize,
        /// The pairs came from a sweep-line join of both sides rather than from probing the
        /// index with each geometry of `probe` (both sides were large).
        sweep: bool,
    },
    /// A test between two variables answered on term ids (the tripletrail store): both sides
    /// evaluated on ids, their geometries swept with the margin on `probe` (the side with fewer
    /// geometries), and the joined rows handed to the evaluation as a table of `rows` rows.
    IdJoin {
        a: Variable,
        b: Variable,
        rows_a: usize,
        rows_b: usize,
        probe: Variable,
        pairs: usize,
        rows: usize,
    },
    /// A candidate block placed before the triples binding its variables with `LATERAL`, so
    /// they are looked up per candidate: the evaluator's own guess would have started from
    /// `start`, estimated at `start_rows`, rather than from the block's `rows`. When the
    /// triples fall into groups only the block connects, `start_rows` is the estimate of the
    /// groups' cartesian product, which the evaluator would build.
    Pin {
        variables: Vec<Variable>,
        rows: usize,
        start: String,
        start_rows: f64,
    },
}

impl std::fmt::Display for Decision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Constant {
                var,
                candidates,
                rows,
                inject,
            } => write!(
                f,
                "{} {var}: ~{candidates} candidates vs ~{rows:.0} rows",
                if *inject {
                    "inject VALUES for"
                } else {
                    "leave to FILTER"
                }
            ),
            Self::IdJoin {
                a,
                b,
                rows_a,
                rows_b,
                probe,
                pairs,
                rows,
            } => write!(
                f,
                "join {a} ({rows_a} rows) x {b} ({rows_b} rows) on term ids: sweep-line join, \
                 margin on {probe}, {pairs} pairs, a table of {rows} rows"
            ),
            Self::Join {
                a,
                b,
                rows_a,
                rows_b,
                probe,
                by_estimate,
                evaluated,
                sweep,
            } => {
                let show = |r: &Option<f64>| r.map_or("?".to_owned(), |r| format!("~{r:.0}"));
                write!(
                    f,
                    "join {a} ({}) x {b} ({}): {} {probe} {}, {evaluated} side(s) evaluated",
                    show(rows_a),
                    show(rows_b),
                    if *sweep {
                        "sweep-line join, margin on"
                    } else {
                        "index nested loop, probe"
                    },
                    if *by_estimate {
                        "by estimate"
                    } else {
                        "by evaluation"
                    }
                )
            }
            Self::Pin {
                variables,
                rows,
                start,
                start_rows,
            } => {
                let vars: Vec<String> = variables.iter().map(ToString::to_string).collect();
                write!(
                    f,
                    "pin VALUES ({}) of {rows} rows before {start} (~{start_rows:.0} rows)",
                    vars.join(" ")
                )
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RewriteStats {
    /// FILTERs against a constant geometry answered through the index.
    pub filters: usize,
    /// Spatial joins between two variables answered through the index.
    pub joins: usize,
    /// GeoSPARQL relation triples (`?a geo:sfIntersects ?b`) rewritten to geometry tests.
    pub triples: usize,
    /// Virtual property triples (`?g geo:hasMetricLength ?l`) computed from geometries.
    pub virtual_properties: usize,
    /// Geometries (or pairs, for joins) put in the generated VALUES blocks.
    pub candidates: usize,
    /// Time spent in index lookups, side evaluation and exact tests.
    pub lookup: Duration,
    /// Constant tests the cost model left to the FILTER (see [`Decision::Constant`]).
    pub skipped: usize,
    /// Join sides evaluated to find the geometries to probe the index with.
    pub sides_evaluated: usize,
    /// Joins answered by the sweep-line join (see [`Decision::Join`]).
    pub sweeps: usize,
    /// Of `lookup`, the time spent finding the pairs of the joins once their sides were known
    /// (by probing the index or by sweeping).
    pub pairing: Duration,
    /// Candidate blocks placed before the triples binding their variables
    /// (see [`Decision::Pin`]).
    pub pinned: usize,
    /// What the cost model decided, in order. Empty when the context gives no estimates.
    pub decisions: Vec<Decision>,
    /// FILTER conjuncts answered exactly by their `VALUES` block and dropped from the FILTER,
    /// so the evaluator does not test them again on every row.
    pub answered: usize,
    /// Joins whose block binds every variable of both sides from their evaluated rows, so
    /// the sides' triples were dropped from the query.
    pub materialized: usize,
    /// Indexed geometries an `st:` nearest-neighbour query left out because they are in
    /// another CRS than its constant, which `st:` distances refuse (#520).
    pub other_crs: usize,
    /// The query memory (bytes) a join on term ids would have passed with its sides, boxes
    /// and table (#811): the query then fails with the memory error.
    pub over_memory: Option<usize>,
    /// Constant tests left to the FILTER because their `VALUES` block would have passed the
    /// query memory (#1551).
    pub values_over_memory: usize,
    /// Of those, the tests joined as a table of their candidates' term ids instead (#1556).
    pub id_blocks: usize,
}

/// How many copies of a constant test's `VALUES` block a query holds at once on its way to
/// the evaluator (the rewrite's, the algebra's, the optimizer's and the plan's), measured on
/// a block of 48k WKT literals (#1551).
const VALUES_COPIES: usize = 4;

/// The heap a literal takes: its text and datatype, and the term around them.
fn literal_bytes(l: &Literal) -> usize {
    l.value().len() + l.datatype().as_str().len() + std::mem::size_of::<Literal>()
}

/// How far to grow a geometry's bounding box before probing the index.
#[derive(Clone, Copy)]
enum Margin {
    None,
    /// In the units of the coordinates.
    Planar(f64),
    /// In metres; converted to degrees for geographic coordinates.
    Metres(f64),
}

impl Margin {
    /// The margin for the side of a join that is not grown.
    fn other_side(self) -> Self {
        match self {
            Margin::Metres(_) => Margin::Metres(0.0),
            _ => Margin::None,
        }
    }

    fn envelope(self, geom: &Geom) -> Option<AABB<[f64; 2]>> {
        let rect = geom.geometry.bounding_rect()?;
        Some(self.around(
            &geom.crs,
            [rect.min().x, rect.min().y, rect.max().x, rect.max().y],
        ))
    }

    /// The box `bbox` (west, south, east, north) in `crs`, grown by the margin.
    fn around(self, crs: &Crs, bbox: [f64; 4]) -> AABB<[f64; 2]> {
        let [x0, y0, x1, y1] = bbox;
        let (dx, dy) = match self {
            Margin::None => (0.0, 0.0),
            Margin::Planar(d) => (d, d),
            Margin::Metres(d) if crs.is_geographic() => {
                let dy = d / METRES_PER_DEGREE;
                let lat = y0.abs().max(y1.abs()) + dy;
                let dx = if lat >= 89.0 {
                    360.0
                } else {
                    d / (METRES_PER_DEGREE * lat.to_radians().cos())
                };
                (dx, dy)
            }
            // On the ground (#1795): the most units a metre takes at the latitude the margin
            // reaches.
            Margin::Metres(d) if tripletrail_geo::is_measured_on_the_ground(crs) => {
                let latitude = |y| tripletrail_geo::ground_latitude(crs, y).abs();
                let (a, b) = (latitude(y0), latitude(y1));
                let lat = a.max(b) + d.max(0.0) / METRES_PER_DEGREE;
                let d = if a.is_nan() || b.is_nan() || lat >= 89.0 {
                    1e30
                } else {
                    d * tripletrail_geo::most_units_per_metre(crs, lat)
                };
                (d, d)
            }
            // In the CRS's own unit (#529); a CRS of unknown unit gives no distance at all,
            // so any box will do.
            Margin::Metres(d) => {
                let d = d / tripletrail_geo::metres_per_unit(crs).unwrap_or(1.0);
                (d, d)
            }
        };
        // What is near over the 180 degree meridian is at the other end of the world, and what
        // is wider than half of it may be a narrow one across the meridian (#2348).
        let round = match self {
            Margin::Metres(_) if crs.is_geographic() => 180.0,
            Margin::Metres(_) if tripletrail_geo::is_measured_on_the_ground(crs) => {
                HALF_EQUATOR / tripletrail_geo::metres_per_unit(crs).unwrap_or(1.0)
            }
            _ => f64::INFINITY,
        };
        if x0 - dx < -round || x1 + dx > round || x1 - x0 > round {
            return AABB::from_corners([-1e30, y0 - dy], [1e30, y1 + dy]);
        }
        AABB::from_corners([x0 - dx, y0 - dy], [x1 + dx, y1 + dy])
    }

    /// The box in the coordinates of `to` that holds every point within the margin of the
    /// box `bbox` in `from` (#525): the margin taken in `from` and the box transformed, or
    /// the box transformed and the margin taken in `to`, whichever is larger, since a
    /// distance is measured in the CRS of the function's first geometry. A box that does not
    /// transform (it reaches past what the projection covers) takes in everything. `None`
    /// when either CRS cannot be transformed.
    fn around_in(self, from: &Crs, bbox: [f64; 4], to: &Crs) -> Option<AABB<[f64; 2]>> {
        if !is_supported_crs(from) || !is_supported_crs(to) {
            return None;
        }
        let everything = AABB::from_corners([-1e30, -1e30], [1e30, 1e30]);
        let grown = self.around(from, bbox);
        let (lo, hi) = (grown.lower(), grown.upper());
        let (Some(a), Some(b)) = (
            box_into([lo[0], lo[1], hi[0], hi[1]], from, to),
            box_into(bbox, from, to),
        ) else {
            return Some(everything);
        };
        let b = self.around(to, b);
        let (b0, b1) = (b.lower(), b.upper());
        let [x0, y0, x1, y1] = [
            a[0].min(b0[0]),
            a[1].min(b0[1]),
            a[2].max(b1[0]),
            a[3].max(b1[1]),
        ];
        // For the curves between the transformed points of the boundary.
        let (dx, dy) = ((x1 - x0) * 0.01 + 1e-9, (y1 - y0) * 0.01 + 1e-9);
        Some(AABB::from_corners([x0 - dx, y0 - dy], [x1 + dx, y1 + dy]))
    }
}

/// The bounding box (west, south, east, north) in `to` of the box `bbox` in `from`: of its
/// boundary, 8 points to a side. A transformation maps the boundary of a box onto the
/// boundary of its image, so the points' box is the image's but for the curves between
/// them. `None` when a point does not transform.
fn box_into(bbox: [f64; 4], from: &Crs, to: &Crs) -> Option<[f64; 4]> {
    const STEPS: usize = 8;
    let [mut x0, mut y0, mut x1, mut y1] = bbox;
    if from.is_geographic() {
        (x0, x1) = (x0.max(-180.0), x1.min(180.0));
        (y0, y1) = (y0.max(-90.0), y1.min(90.0));
    }
    let mut points = Vec::with_capacity(4 * (STEPS + 1));
    for i in 0..=STEPS {
        let t = i as f64 / STEPS as f64;
        let (x, y) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
        points.extend([(x, y0), (x, y1), (x0, y), (x1, y)].map(geo::Point::from));
    }
    let moved = tripletrail_geo::transform(&geo::MultiPoint(points).into(), from, to)?;
    let r = moved.bounding_rect()?;
    // An edge bends between its points (a parallel is an arc in Lambert 72), its lowest point
    // below them all: widened by a hundredth of the box so that a feature on the edge is not
    // lost (#521). Between two projected CRSs the edges bend too, so for every pair; a few
    // more candidates only, as each is tested exactly.
    let (dx, dy) = (r.width() / 100.0, r.height() / 100.0);
    Some([
        r.min().x - dx,
        r.min().y - dy,
        r.max().x + dx,
        r.max().y + dy,
    ])
}

#[derive(Clone, Copy)]
enum Cmp {
    True,
    Less(f64),
    LessOrEqual(f64),
}

/// A geometry argument of the tested function: a variable, or a constant parsed once.
#[derive(Clone)]
enum Slot {
    Var(Variable),
    Const(Term, Option<Arc<Geom>>),
}

/// Sets of literals, hashed on a sample of their text (geometry literals can be long).
pub(crate) type LiteralSet = HashSet<Literal, FastBuildHasher>;

/// An indexable spatial test: a function of one or two store geometries.
struct Plan {
    /// The test on parsed geometries.
    pred: GeomPredicate,
    /// The two geometry arguments.
    args: [Slot; 2],
    /// The constant arguments after them (a unit, a distance).
    extra: Vec<Term>,
    margin: Margin,
    cmp: Cmp,
    /// A `geof:` function, which takes geometries in another CRS than the first's (#525);
    /// `st:` functions refuse them.
    geof: bool,
    /// The FILTER conjunct this plan tests, dropped from the FILTER when the candidates the
    /// plan puts in a `VALUES` block were all tested exactly.
    conjunct: Expression,
}

enum Shape {
    /// `var` against a constant geometry.
    Constant { var: Variable, constant: Term },
    /// Two variables.
    Join { a: Variable, b: Variable },
}

impl Plan {
    /// Keeps the test of a pair to the limits of its query.
    fn keep_to(&mut self, limits: &Limits) {
        self.pred = limits.on(Arc::clone(&self.pred));
    }

    fn shape(&self) -> Option<Shape> {
        match (&self.args[0], &self.args[1]) {
            (Slot::Var(v), Slot::Const(c, _)) | (Slot::Const(c, _), Slot::Var(v)) => {
                Some(Shape::Constant {
                    var: v.clone(),
                    constant: c.clone(),
                })
            }
            (Slot::Var(a), Slot::Var(b)) if a != b => Some(Shape::Join {
                a: a.clone(),
                b: b.clone(),
            }),
            _ => None,
        }
    }

    /// Whether the test holds with each variable bound to the geometry `bind` gives it.
    fn accepts<'g>(&'g self, bind: &dyn Fn(&Variable) -> &'g Geom) -> bool {
        self.passes(bind).is_some()
    }

    /// The value of the tested function (a distance, 1 for a relation that holds) with each
    /// variable bound to the geometry `bind` gives it, if the test holds.
    fn passes<'g>(&'g self, bind: &dyn Fn(&Variable) -> &'g Geom) -> Option<f64> {
        let geometry = |s: &'g Slot| match s {
            Slot::Var(v) => Some(bind(v)),
            Slot::Const(_, g) => g.as_deref(),
        };
        let (a, b) = (geometry(&self.args[0])?, geometry(&self.args[1])?);
        let v = (self.pred)(a, b, &self.extra)?;
        match self.cmp {
            Cmp::True => v == 1.0,
            Cmp::Less(d) => v < d,
            Cmp::LessOrEqual(d) => v <= d,
        }
        .then_some(v)
    }

    /// Whether the test holds between two empty geometries, as `sfEquals` does (#1712). Those
    /// are in no index and have no box, so a join looks for them apart.
    fn joins_empties(&self) -> bool {
        static EMPTY: LazyLock<Option<Arc<Geom>>> = LazyLock::new(|| {
            parse_wkt_literal(&Term::Literal(Literal::new_typed_literal(
                "POINT EMPTY",
                NamedNode::new_unchecked(format!("{GEO}wktLiteral")),
            )))
        });
        EMPTY.as_ref().is_some_and(|g| self.accepts_one(g))
    }

    /// The distance call this plan compares (`geof:distance(?a, ?b, unit) < d`), if it is one.
    fn distance_call(&self) -> Option<&Expression> {
        let call = match &self.conjunct {
            Expression::Less(a, _) | Expression::LessOrEqual(a, _) => a,
            Expression::Greater(_, b) | Expression::GreaterOrEqual(_, b) => b,
            _ => return None,
        };
        matches!(&**call, Expression::FunctionCall(f, _) if custom(f).is_some_and(is_distance))
            .then_some(&**call)
    }

    /// [`Plan::accepts`] with every variable bound to `g` (a test against a constant).
    fn accepts_one(&self, g: &Geom) -> bool {
        self.accepts(&|_| g)
    }

    /// The value of the tested function with every variable bound to `g`; `None` for an
    /// error.
    fn value_one(&self, g: &Geom) -> Option<f64> {
        fn geometry<'g>(s: &'g Slot, g: &'g Geom) -> Option<&'g Geom> {
            match s {
                Slot::Var(_) => Some(g),
                Slot::Const(_, c) => c.as_deref(),
            }
        }
        let (a, b) = (geometry(&self.args[0], g)?, geometry(&self.args[1], g)?);
        (self.pred)(a, b, &self.extra)
    }

    /// Whether the test can hold between geometries in different coordinate spaces: a
    /// `geof:` function, unless the server refuses mixed CRSs (`--strict-crs`).
    fn crosses_crs(&self) -> bool {
        self.geof && !strict_crs()
    }

    /// Whether a search in the lon/lat frame across CRSs is made once per CRS there: for a
    /// distance, which a projected CRS measures in its own metres, longer or shorter than on
    /// the ground by its scale (well under 0.9 for ETRS89-LAEA far from its centre), so the
    /// margin is taken in each CRS's own coordinates as the test measures it.
    fn frame_per_crs(&self) -> bool {
        self.crosses_crs() && !matches!(self.margin, Margin::None)
    }

    /// The box to search in the lon/lat frame for geometries (of the CRS `only`, or of any
    /// when the test needs no margin or stays in one CRS: see [`Plan::frame_per_crs`]) that
    /// may pass the test with one whose box is `bbox` in `from`: grown by the margin in the
    /// coordinates the test measures it in, as [`Plan::reach_in`] does, and taken into the
    /// frame. `None` when none can, or a CRS cannot be transformed.
    fn in_frame(&self, from: &Crs, bbox: [f64; 4], only: Option<&Crs>) -> Option<AABB<[f64; 2]>> {
        let into_frame = |crs: &Crs, b: AABB<[f64; 2]>| {
            if crs.is_geographic() {
                Some(b)
            } else {
                Margin::None.around_in(crs, corners_of(b), &Crs::Crs84)
            }
        };
        match only.filter(|o| !same_space(o, from)) {
            None => into_frame(from, self.margin.around(from, bbox)),
            Some(to) => into_frame(to, self.reach_in(from, bbox, to)?),
        }
    }

    /// The box to search in the coordinate space of `to` for geometries that may pass the
    /// test with one whose box is `bbox` in `from`. `None` when none can (the same space is
    /// [`Margin::around`]).
    fn reach_in(&self, from: &Crs, bbox: [f64; 4], to: &Crs) -> Option<AABB<[f64; 2]>> {
        if same_space(from, to) {
            return Some(self.margin.around(from, bbox));
        }
        if !self.crosses_crs() {
            return None;
        }
        self.margin.around_in(from, bbox, to)
    }
}

/// The searches of `index` for the geometries that may pass `plan` against the constant
/// `geom`. `None` for an empty geometry.
fn reach(index: &SpatialIndex, plan: &Plan, geom: &Geom) -> Option<Vec<Search>> {
    let r = geom.geometry.bounding_rect()?;
    let bbox = [r.min().x, r.min().y, r.max().x, r.max().y];
    Some(searches(index, plan, &geom.crs, bbox, None))
}

/// The searches of `index` for the geometries (of the CRS `only`, or of every CRS) that may
/// pass `plan` with one whose box is `bbox` in `crs` (#669): in the frame tree, that box
/// grown by the margin and taken into the lon/lat frame once, for the geometries of `crs`
/// or, for a `geof:` test, of any CRS; in the tree of each CRS without frame boxes that the
/// test reaches, the box in that CRS's coordinates.
fn searches(
    index: &SpatialIndex,
    plan: &Plan,
    crs: &Crs,
    bbox: [f64; 4],
    only: Option<&Crs>,
) -> Vec<Search> {
    let mut out = Vec::new();
    let wide = matches!(plan.margin, Margin::Metres(_));
    let reached = |target: &Crs| same_space(target, crs) || plan.crosses_crs();
    if only.is_none() && plan.frame_per_crs() {
        // A distance across CRSs: each CRS of the frame with its own box.
        for target in index.frame_spaces() {
            if let Some(envelope) = plan.in_frame(crs, bbox, Some(&target)) {
                out.push(Search::Frame {
                    only: Some(target),
                    envelope,
                    wide,
                });
            }
        }
    } else if only.is_none_or(reached)
        && let Some(envelope) = plan.in_frame(crs, bbox, only)
    {
        let only = match only {
            Some(o) => Some(o.clone()),
            None if plan.crosses_crs() => None,
            None => Some(crs.clone()),
        };
        out.push(Search::Frame {
            only,
            envelope,
            wide,
        });
    }
    for iri in index.own_trees() {
        let target = Crs::Other(iri.to_owned());
        if only.is_some_and(|o| !same_space(o, &target)) {
            continue;
        }
        if let Some(envelope) = plan.reach_in(crs, bbox, &target) {
            out.push(Search::Own {
                iri: iri.to_owned(),
                envelope,
            });
        }
    }
    out
}

/// The rows read to see in which coordinate systems a pattern's geometries are.
const SYSTEMS_SAMPLE: usize = 200;

/// The most graphs of a `FROM` read for that.
const SYSTEMS_GRAPHS: usize = 16;

/// What of `p` says where its variables come from: its triples, `VALUES`, unions and short
/// paths. Tests, optional parts and what takes long to compute are left out, so it may match
/// more than `p` does.
fn sources(p: &GraphPattern) -> Option<GraphPattern> {
    use GraphPattern as G;
    fn short(p: &spargebra::algebra::PropertyPathExpression) -> bool {
        use spargebra::algebra::PropertyPathExpression as P;
        match p {
            P::NamedNode(_) => true,
            P::Reverse(a) => short(a),
            P::Sequence(a, b) | P::Alternative(a, b) => short(a) && short(b),
            _ => false,
        }
    }
    match p {
        G::Bgp { .. } | G::Values { .. } => Some(p.clone()),
        G::Path { path, .. } => short(path).then(|| p.clone()),
        G::Join { left, right } => match (sources(left), sources(right)) {
            (Some(a), Some(b)) => Some(join(a, b)),
            (a, b) => a.or(b),
        },
        G::Union { left, right } => Some(G::Union {
            left: Box::new(sources(left)?),
            right: Box::new(sources(right)?),
        }),
        G::Graph { name, inner } => Some(G::Graph {
            name: name.clone(),
            inner: Box::new(sources(inner)?),
        }),
        G::Extend {
            inner,
            variable,
            expression,
        } if is_geometry_call(expression) => Some(G::Extend {
            inner: Box::new(sources(inner)?),
            variable: variable.clone(),
            expression: expression.clone(),
        }),
        G::Filter { inner, .. }
        | G::Extend { inner, .. }
        | G::LeftJoin { left: inner, .. }
        | G::Lateral { left: inner, .. }
        | G::Minus { left: inner, .. } => sources(inner),
        _ => None,
    }
}

/// A box as `[west, south, east, north]`.
fn corners_of(b: AABB<[f64; 2]>) -> [f64; 4] {
    [b.lower()[0], b.lower()[1], b.upper()[0], b.upper()[1]]
}

/// The bounding box of a geometry as `[west, south, east, north]`; `None` for an empty one.
pub fn box_of(geometry: &Geom) -> Option<[f64; 4]> {
    let r = geometry.geometry.bounding_rect()?;
    Some([r.min().x, r.min().y, r.max().x, r.max().y])
}

/// Whether two CRSs share a coordinate space (one tree of the index).
fn same_space(a: &Crs, b: &Crs) -> bool {
    match (a, b) {
        (Crs::Other(a), Crs::Other(b)) => a == b,
        (Crs::Other(_), _) | (_, Crs::Other(_)) => false,
        _ => true,
    }
}

fn literal_number(e: &Expression) -> Option<f64> {
    match e {
        Expression::Literal(l) => l.value().parse().ok(),
        _ => None,
    }
}

/// The two geometry arguments (variables or literals), then the constant extras.
fn slots(args: &[Expression]) -> Option<([Slot; 2], Vec<Term>)> {
    let geometry = |a: &Expression| match a {
        Expression::Variable(v) => Some(Slot::Var(v.clone())),
        Expression::Literal(l) => {
            let t = Term::Literal(l.clone());
            let g = parse_wkt_literal(&t);
            Some(Slot::Const(t, g))
        }
        _ => None,
    };
    let [a, b, rest @ ..] = args else {
        return None;
    };
    let extra = rest
        .iter()
        .map(|a| match a {
            Expression::Literal(l) => Some(Term::Literal(l.clone())),
            Expression::NamedNode(n) => Some(n.clone().into()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some(([geometry(a)?, geometry(b)?], extra))
}

fn custom(f: &Function) -> Option<&str> {
    match f {
        Function::Custom(n) => Some(n.as_str()),
        _ => None,
    }
}

fn is_indexable_relation(iri: &str) -> bool {
    iri.strip_prefix(GEOF)
        .is_some_and(|n| RELATIONS.contains(&n) && !NOT_INDEXABLE.contains(&n))
        || iri
            .strip_prefix(ST)
            .is_some_and(|n| ST_RELATIONS.contains(&n))
}

/// Indexable conjuncts of a FILTER expression.
fn plans(expr: &Expression, out: &mut Vec<Plan>) {
    match expr {
        Expression::And(a, b) => {
            plans(a, out);
            plans(b, out);
        }
        Expression::FunctionCall(f, args) => {
            let Some(iri) = custom(f) else { return };
            if is_indexable_relation(iri) && args.len() == 2 {
                if let (Some((args, extra)), Some(pred)) = (slots(args), geom_predicate(iri)) {
                    out.push(Plan {
                        pred,
                        args,
                        extra,
                        margin: Margin::None,
                        cmp: Cmp::True,
                        geof: iri.starts_with(GEOF),
                        conjunct: expr.clone(),
                    });
                }
                return;
            }
            let within: fn(f64) -> Margin = match iri.strip_prefix(ST) {
                Some("ST_DWithin") => Margin::Planar,
                Some("ST_DWithinSphere") => Margin::Metres,
                _ => return,
            };
            if args.len() != 3 {
                return;
            }
            if let (Some(d), Some((args, extra)), Some(pred)) =
                (literal_number(&args[2]), slots(args), geom_predicate(iri))
            {
                out.push(Plan {
                    pred,
                    args,
                    extra,
                    margin: within(d),
                    cmp: Cmp::True,
                    geof: false,
                    conjunct: expr.clone(),
                });
            }
        }
        Expression::Less(a, b) => out.extend(compared(distance_plan(a, b, Cmp::Less), expr)),
        Expression::LessOrEqual(a, b) => {
            out.extend(compared(distance_plan(a, b, Cmp::LessOrEqual), expr))
        }
        Expression::Greater(a, b) => out.extend(compared(distance_plan(b, a, Cmp::Less), expr)),
        Expression::GreaterOrEqual(a, b) => {
            out.extend(compared(distance_plan(b, a, Cmp::LessOrEqual), expr))
        }
        _ => {}
    }
}

/// A distance plan with the comparison `expr` as its conjunct.
fn compared(plan: Option<Plan>, expr: &Expression) -> Option<Plan> {
    plan.map(|p| Plan {
        conjunct: expr.clone(),
        ..p
    })
}

/// `expr` without the conjuncts in `answered`, or `None` if nothing is left.
fn without_conjuncts(expr: Expression, answered: &[&Expression]) -> Option<Expression> {
    match expr {
        Expression::And(a, b) => match (
            without_conjuncts(*a, answered),
            without_conjuncts(*b, answered),
        ) {
            (Some(a), Some(b)) => Some(Expression::And(Box::new(a), Box::new(b))),
            (a, b) => a.or(b),
        },
        e if answered.contains(&&e) => None,
        e => Some(e),
    }
}

/// `distance(a, b [, unit]) < d`
fn distance_plan(call: &Expression, bound: &Expression, cmp: fn(f64) -> Cmp) -> Option<Plan> {
    let Expression::FunctionCall(f, args) = call else {
        return None;
    };
    let iri = custom(f)?;
    let d = literal_number(bound)?;
    let margin = if iri == format!("{GEOF}distance") {
        let unit = match args.get(2) {
            None => "metre",
            Some(Expression::NamedNode(n)) => n.as_str().strip_prefix(UOM)?,
            _ => return None,
        };
        match unit {
            "metre" => Margin::Metres(d),
            "kilometre" => Margin::Metres(d * 1000.0),
            "degree" => Margin::Planar(d),
            _ => return None,
        }
    } else if iri == format!("{ST}ST_Distance") {
        Margin::Planar(d)
    } else if iri == format!("{ST}ST_DistanceSphere") {
        Margin::Metres(d)
    } else {
        return None;
    };
    let (args, extra) = slots(args)?;
    Some(Plan {
        pred: geom_predicate(iri)?,
        args,
        extra,
        margin,
        cmp: cmp(d),
        geof: iri.starts_with(GEOF),
        // Set by `plans` to the comparison; a nearest-neighbour plan has none.
        conjunct: call.clone(),
    })
}

/// What a group fixes for its FILTER (#727): the variables bound to the same constant in every
/// row (a `BIND` of a constant, a `VALUES` block of one row), and those bound by a `BIND` of a
/// distance whose arguments are all bound where it is evaluated. Only the group's own
/// mandatory parts count: not what is under an `OPTIONAL`, a `UNION`, a `MINUS` or a
/// sub-select.
#[derive(Default)]
struct Fixed {
    constants: HashMap<Variable, Expression>,
    distances: HashMap<Variable, Expression>,
}

impl Fixed {
    fn of(p: &GraphPattern) -> Self {
        let mut out = Self::default();
        out.add(p);
        // A distance BIND that fails leaves its variable unbound, for another pattern of the
        // group to bind: only a variable the BIND alone binds is the distance everywhere.
        out.distances.retain(|v, _| binders(p, v) == 1);
        out
    }

    fn add(&mut self, p: &GraphPattern) {
        use GraphPattern as G;
        match p {
            G::Join { left, right } => {
                self.add(left);
                self.add(right);
            }
            G::LeftJoin { left, .. } | G::Filter { inner: left, .. } => self.add(left),
            G::Extend {
                inner,
                variable,
                expression,
            } => {
                self.add(inner);
                match expression {
                    Expression::Literal(_) | Expression::NamedNode(_) => {
                        self.constants
                            .entry(variable.clone())
                            .or_insert_with(|| expression.clone());
                    }
                    Expression::FunctionCall(f, _) if custom(f).is_some_and(is_distance) => {
                        // Bound before the BIND is evaluated, or the BIND leaves the variable
                        // unbound where the FILTER would compute the distance.
                        // (`certain` leaves out what a BIND binds, so its constants count too.)
                        let mut vars = HashSet::new();
                        let bound = certain(inner);
                        let constants = Fixed::of(inner).constants;
                        if expression_variables(expression, &mut vars)
                            && vars
                                .iter()
                                .all(|v| bound.contains(v) || constants.contains_key(v))
                        {
                            self.distances
                                .entry(variable.clone())
                                .or_insert_with(|| expression.clone());
                        }
                    }
                    _ => {}
                }
            }
            G::Values {
                variables,
                bindings,
            } if bindings.len() == 1 => {
                for (v, t) in variables.iter().zip(&bindings[0]) {
                    let e = match t {
                        Some(GroundTerm::Literal(l)) => Expression::Literal(l.clone()),
                        Some(GroundTerm::NamedNode(n)) => Expression::NamedNode(n.clone()),
                        _ => continue,
                    };
                    self.constants.entry(v.clone()).or_insert(e);
                }
            }
            _ => {}
        }
    }

    /// `e` with the fixed variables replaced: the constants by their value, a distance by
    /// its call (with the constants in its arguments). Inside `EXISTS` and `BOUND`, and in
    /// the expressions it does not walk, the variables stay.
    fn substitute(&self, e: &Expression) -> Expression {
        use Expression as E;
        let s = |e: &Expression| Box::new(self.substitute(e));
        let all = |l: &[Expression]| l.iter().map(|e| self.substitute(e)).collect();
        match e {
            E::Variable(v) => match (self.constants.get(v), self.distances.get(v)) {
                (Some(c), _) => c.clone(),
                (None, Some(call)) => self.substitute(call),
                (None, None) => e.clone(),
            },
            E::And(a, b) => E::And(s(a), s(b)),
            E::Or(a, b) => E::Or(s(a), s(b)),
            E::Not(a) => E::Not(s(a)),
            E::Equal(a, b) => E::Equal(s(a), s(b)),
            E::Greater(a, b) => E::Greater(s(a), s(b)),
            E::GreaterOrEqual(a, b) => E::GreaterOrEqual(s(a), s(b)),
            E::Less(a, b) => E::Less(s(a), s(b)),
            E::LessOrEqual(a, b) => E::LessOrEqual(s(a), s(b)),
            E::Add(a, b) => E::Add(s(a), s(b)),
            E::Subtract(a, b) => E::Subtract(s(a), s(b)),
            E::Multiply(a, b) => E::Multiply(s(a), s(b)),
            E::Divide(a, b) => E::Divide(s(a), s(b)),
            E::UnaryPlus(a) => E::UnaryPlus(s(a)),
            E::UnaryMinus(a) => E::UnaryMinus(s(a)),
            E::FunctionCall(f, args) => E::FunctionCall(f.clone(), all(args)),
            _ => e.clone(),
        }
    }

    fn is_empty(&self) -> bool {
        self.constants.is_empty() && self.distances.is_empty()
    }
}

/// How many patterns of `p` may bind `v`: triple patterns, paths, BINDs and VALUES that name
/// it, and the groups and subqueries that return it.
fn binders(p: &GraphPattern, v: &Variable) -> usize {
    use GraphPattern as G;
    match p {
        G::Bgp { patterns } => patterns
            .iter()
            .filter(|t| in_scope(&bgp(vec![(*t).clone()])).contains(v))
            .count(),
        G::Join { left, right } | G::Union { left, right } | G::LeftJoin { left, right, .. } => {
            binders(left, v) + binders(right, v)
        }
        G::Extend {
            inner, variable, ..
        } => binders(inner, v) + usize::from(variable == v),
        G::Filter { inner, .. }
        | G::Distinct { inner }
        | G::Reduced { inner }
        | G::Slice { inner, .. }
        | G::OrderBy { inner, .. } => binders(inner, v),
        other => usize::from(in_scope(other).contains(v)),
    }
}

/// The distance functions [`distance_plan`] plans.
fn is_distance(iri: &str) -> bool {
    iri.strip_prefix(GEOF) == Some("distance")
        || matches!(
            iri.strip_prefix(ST),
            Some("ST_Distance" | "ST_DistanceSphere")
        )
}

/// Whether every value of `var` in `pattern` is the object of a `geo:asWKT` triple, so the
/// index holds all of them (the nearest-neighbour rewrite needs every value, see
/// [`Knn::bounded`]).
/// Whether every value of `var` in `pattern` is the object of a triple whose predicate the
/// index covers, so every geometry literal among them is in the index. The values that are
/// not geometry literals are an error for every spatial function, so a test of `var` rejects
/// them and a `VALUES` block of indexed literals loses none of its rows.
fn binds_geometry(pattern: &GraphPattern, var: &Variable, predicates: &IndexedPredicates) -> bool {
    binds_through(
        pattern,
        var,
        &|p| match p {
            NamedNodePattern::NamedNode(p) => predicates.covers(p.as_str()),
            NamedNodePattern::Variable(_) => predicates.covers_all(),
        },
        true,
    )
}

/// Whether every value of `var` in `pattern` is the object of a triple whose predicate is
/// `covered`. With `limited`, also through a subselect's `ORDER BY`, `LIMIT` and `REDUCED`,
/// which keep some of its rows (#359): a FILTER or join evaluates such a side once, but the
/// nearest-neighbour rounds would evaluate it again each round, so they leave it alone.
pub fn binds_through(
    pattern: &GraphPattern,
    var: &Variable,
    covered: &dyn Fn(&NamedNodePattern) -> bool,
    limited: bool,
) -> bool {
    let rec = |p: &GraphPattern| binds_through(p, var, covered, limited);
    match pattern {
        GraphPattern::Bgp { patterns } => patterns.iter().any(|t| {
            covered(&t.predicate) && matches!(&t.object, TermPattern::Variable(v) if v == var)
        }),
        GraphPattern::Join { left, right } => rec(left) || rec(right),
        GraphPattern::Union { left, right } => rec(left) && rec(right),
        GraphPattern::Filter { inner, .. }
        | GraphPattern::Graph { inner, .. }
        | GraphPattern::Minus { left: inner, .. }
        | GraphPattern::Distinct { inner } => rec(inner),
        GraphPattern::Reduced { inner }
        | GraphPattern::OrderBy { inner, .. }
        | GraphPattern::Slice { inner, .. } => limited && rec(inner),
        GraphPattern::Project { inner, variables } => variables.contains(var) && rec(inner),
        GraphPattern::Extend {
            inner, variable, ..
        } => variable != var && rec(inner),
        _ => false,
    }
}

/// Adds the variables `e` reads to `out`; false when `e` holds an `EXISTS` (whose pattern may
/// read any variable of the row).
pub fn expression_variables(e: &Expression, out: &mut HashSet<Variable>) -> bool {
    match e {
        Expression::Variable(v) | Expression::Bound(v) => {
            out.insert(v.clone());
            true
        }
        Expression::NamedNode(_) | Expression::Literal(_) => true,
        Expression::Exists(_) => false,
        Expression::FunctionCall(_, args) | Expression::Coalesce(args) => {
            args.iter().all(|a| expression_variables(a, out))
        }
        Expression::In(a, list) => {
            expression_variables(a, out) && list.iter().all(|l| expression_variables(l, out))
        }
        Expression::Or(a, b)
        | Expression::And(a, b)
        | Expression::Equal(a, b)
        | Expression::SameTerm(a, b)
        | Expression::Greater(a, b)
        | Expression::GreaterOrEqual(a, b)
        | Expression::Less(a, b)
        | Expression::LessOrEqual(a, b)
        | Expression::Add(a, b)
        | Expression::Subtract(a, b)
        | Expression::Multiply(a, b)
        | Expression::Divide(a, b) => expression_variables(a, out) && expression_variables(b, out),
        Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => {
            expression_variables(a, out)
        }
        Expression::If(a, b, c) => {
            expression_variables(a, out)
                && expression_variables(b, out)
                && expression_variables(c, out)
        }
    }
}

/// Whether a test reading `used` can go below `p`: through `BIND`s of other variables, `p`
/// is a left join whose left side binds `used` in every row.
fn below_optional(p: &GraphPattern, used: &HashSet<Variable>) -> bool {
    match p {
        GraphPattern::LeftJoin { left, .. } => certain(left).is_superset(used),
        GraphPattern::Extend {
            inner, variable, ..
        } => !used.contains(variable) && below_optional(inner, used),
        _ => false,
    }
}

/// Whether `p` is a `BIND` of one of `used`.
fn binds_one_of(p: &GraphPattern, used: &HashSet<Variable>) -> bool {
    matches!(p, GraphPattern::Extend { variable, .. } if used.contains(variable))
}

/// What stays above the pattern a FILTER is planned on (see [`tests_below_binds`]).
enum Above {
    Bind(Variable, Expression),
    Test(Expression),
}

/// Splits `FILTER(expr) { inner }` at the `BIND`s of the group: the tests to plan, the pattern
/// to plan them on, and what applies above it, outermost first. The same rows: a test that
/// does not read a `BIND`'s variable passes the same rows before the `BIND` as after it.
///
/// A `BIND` that no test reads goes above all of them. One that a test reads, such as the
/// measure in `FILTER(sfIntersects(?a, ?b)) BIND(area(intersection(?a, ?b)) AS ?m)
/// FILTER(?m > 1)`, goes above the spatial tests that do not read it: under it, they are
/// planned on the join of the group's triples, as they are without the `BIND`.
fn tests_below_binds(
    expr: Expression,
    inner: GraphPattern,
) -> (Expression, GraphPattern, Vec<Above>) {
    let mut above = Vec::new();
    let mut tests = Vec::new();
    split_and(expr, &mut tests);
    // The variables of the tests between two geometries.
    let mut joined = HashSet::new();
    for test in &tests {
        if joins_two(test) {
            expression_variables(test, &mut joined);
        }
    }
    let mut inner = if joined.is_empty() {
        inner
    } else {
        binds_last(inner, &joined)
    };
    while let GraphPattern::Extend {
        inner: under,
        variable,
        expression,
    } = inner
    {
        let (reading, free): (Vec<_>, Vec<_>) = tests.iter().cloned().partition(|t| {
            let mut read = HashSet::new();
            !expression_variables(t, &mut read) || read.contains(&variable)
        });
        // A spatial test of what the BIND computes is planned together with the others,
        // unless one of those is a join by itself.
        let sinks = free.iter().any(joins_two)
            || (free.iter().any(is_spatial_test) && !reading.iter().any(is_spatial_test));
        if !reading.is_empty() && !sinks {
            inner = GraphPattern::Extend {
                inner: under,
                variable,
                expression,
            };
            break;
        }
        if let Some(test) = all_of(reading) {
            above.push(Above::Test(test));
        }
        tests = free;
        above.push(Above::Bind(variable, expression));
        inner = *under;
    }
    let expr = all_of(tests).unwrap_or_else(|| Literal::from(true).into());
    (expr, inner, above)
}

/// Takes the tests between two geometries into the sub-select, inner group or `UNION` that gives
/// both of them: `{ SELECT ?a ?b { … FILTER(sfIntersects(?a, ?b)) } }
/// FILTER(distance(?a, ?b) < 1)` is planned as one join with both tests, rather than as a second
/// join of every two geometries of the store (enterprise #320). The same rows: a test drops the
/// same ones there as after it. The tests that stay outside are returned.
fn tests_into_groups(expr: Expression, inner: &mut GraphPattern) -> Option<Expression> {
    let mut tests = Vec::new();
    split_and(expr, &mut tests);
    tests.retain(|test| {
        let mut used = HashSet::new();
        !(joins_two(test)
            && same_each_time(test)
            && expression_variables(test, &mut used)
            && test_into_group(test, inner, &used))
    });
    all_of(tests)
}

/// Puts `test`, which reads `used`, into the group of `p` that gives all of them; whether there
/// is one. Not into a sub-select with a `LIMIT` or `OFFSET`, which counts its rows before the
/// test.
fn test_into_group(test: &Expression, p: &mut GraphPattern, used: &HashSet<Variable>) -> bool {
    use GraphPattern as G;
    match p {
        G::Project { inner, variables } => {
            let mut under = &mut **inner;
            while let G::OrderBy { inner, .. } = under {
                under = inner;
            }
            let given = used.iter().all(|v| variables.contains(v))
                && !matches!(under, G::Group { .. } | G::Slice { .. });
            if given {
                add_test(test, under, used);
            }
            given
        }
        G::Distinct { inner } | G::Reduced { inner } => test_into_group(test, inner, used),
        // The FILTER of a group inside this one.
        G::Filter { inner, .. } => {
            if !test_into_group(test, inner, used) {
                add_test(test, p, used);
            }
            true
        }
        G::Union { left, right } => {
            for branch in [left, right] {
                if !test_into_group(test, branch, used) {
                    add_test(test, branch, used);
                }
            }
            true
        }
        G::Extend {
            inner, variable, ..
        } => !used.contains(variable) && test_into_group(test, inner, used),
        // A side that leaves one of them unbound gets it from the other.
        G::Join { left, right } => [left, right]
            .into_iter()
            .any(|p| certain(p).is_superset(used) && test_into_group(test, p, used)),
        G::LeftJoin { left, .. } => {
            certain(left).is_superset(used) && test_into_group(test, left, used)
        }
        _ => false,
    }
}

/// `p` with `test`, which reads `used`, in one FILTER with the tests that are there, below the
/// `BIND`s of other variables, so that one join answers them all.
fn add_test(test: &Expression, p: &mut GraphPattern, used: &HashSet<Variable>) {
    use GraphPattern as G;
    match p {
        G::Extend {
            inner, variable, ..
        } if !used.contains(variable) => add_test(test, inner, used),
        G::Filter { expr, .. } => {
            let there = std::mem::replace(expr, Literal::from(true).into());
            *expr = Expression::And(Box::new(there), Box::new(test.clone()));
        }
        p => {
            let inner = std::mem::replace(p, bgp(Vec::new()));
            *p = G::Filter {
                expr: test.clone(),
                inner: Box::new(inner),
            };
        }
    }
}

/// Whether a sub-select among the join operands of `p` gives both `a` and `b`: it is evaluated by
/// itself and its rows are the pairs, so a test of them needs no join.
fn sub_select_gives(p: &GraphPattern, a: &Variable, b: &Variable) -> bool {
    match p {
        GraphPattern::Join { left, right } => {
            sub_select_gives(left, a, b) || sub_select_gives(right, a, b)
        }
        p if is_sub_select(p) => {
            let given = certain(p);
            given.contains(a) && given.contains(b)
        }
        _ => false,
    }
}

/// Whether `e` gives the same value each time for the same row: no `RAND()`, `UUID()`,
/// `STRUUID()` or `BNODE()`, no `EXISTS`, and of the functions with an IRI only the geometry
/// functions and casts (a user-defined function may call any of those).
fn same_each_time(e: &Expression) -> bool {
    use Expression as E;
    match e {
        E::Variable(_) | E::Bound(_) | E::NamedNode(_) | E::Literal(_) => true,
        E::Exists(_)
        | E::FunctionCall(
            Function::Rand | Function::Uuid | Function::StrUuid | Function::BNode,
            _,
        ) => false,
        E::FunctionCall(f, args) => {
            custom(f).is_none_or(|iri| [GEOF, ST, XSD].iter().any(|ns| iri.starts_with(ns)))
                && args.iter().all(same_each_time)
        }
        E::Coalesce(args) => args.iter().all(same_each_time),
        E::In(a, list) => same_each_time(a) && list.iter().all(same_each_time),
        E::Or(a, b)
        | E::And(a, b)
        | E::Equal(a, b)
        | E::SameTerm(a, b)
        | E::Greater(a, b)
        | E::GreaterOrEqual(a, b)
        | E::Less(a, b)
        | E::LessOrEqual(a, b)
        | E::Add(a, b)
        | E::Subtract(a, b)
        | E::Multiply(a, b)
        | E::Divide(a, b) => same_each_time(a) && same_each_time(b),
        E::UnaryPlus(a) | E::UnaryMinus(a) | E::Not(a) => same_each_time(a),
        E::If(a, b, c) => [a, b, c].into_iter().all(|e| same_each_time(e)),
    }
}

/// The conjunction of `tests`, if there are any.
fn all_of(tests: Vec<Expression>) -> Option<Expression> {
    tests
        .into_iter()
        .reduce(|a, b| Expression::And(Box::new(a), Box::new(b)))
}

/// Whether the index can answer `test`.
fn is_spatial_test(test: &Expression) -> bool {
    let mut found = Vec::new();
    plans(test, &mut found);
    !found.is_empty()
}

/// The operands of a join that give at least the rows of `p`, with the tests on them: what
/// `p` leaves out (`OPTIONAL`, `MINUS`), computes (`BIND`), or tests between two geometries or
/// with `EXISTS` is dropped, and so is an operand that may give other rows the next time
/// (`LIMIT`, `SERVICE`). `false` when nothing of `p` can be used.
fn at_least(p: &GraphPattern, parts: &mut Vec<GraphPattern>, tests: &mut Vec<Expression>) -> bool {
    use GraphPattern as G;
    let whole = |p: &GraphPattern| {
        let (mut parts, mut tests) = (Vec::new(), Vec::new());
        at_least(p, &mut parts, &mut tests).then(|| tested(parts, tests))?
    };
    match p {
        G::Bgp { patterns } if patterns.is_empty() => {}
        G::Bgp { .. } | G::Path { .. } | G::Values { .. } => cost::join_parts(p, parts),
        G::Join { left, right } => {
            let left = at_least(left, parts, tests);
            return at_least(right, parts, tests) || left;
        }
        G::LeftJoin { left: inner, .. }
        | G::Minus { left: inner, .. }
        | G::Lateral { left: inner, .. }
        | G::Extend { inner, .. }
        | G::Distinct { inner }
        | G::Reduced { inner }
        | G::OrderBy { inner, .. } => return at_least(inner, parts, tests),
        G::Filter { expr, inner } => {
            let (mut own, mut conjuncts) = (Vec::new(), Vec::new());
            if !at_least(inner, &mut own, tests) {
                return false;
            }
            split_and(expr.clone(), &mut conjuncts);
            // Read above the group, a variable must have the value it has in it.
            let bound: HashSet<Variable> = own.iter().flat_map(certain).collect();
            tests.extend(conjuncts.into_iter().filter(|c| {
                let mut read = HashSet::new();
                same_each_time(c)
                    && !joins_two(&with_calls_named(c))
                    && expression_variables(c, &mut read)
                    && read.is_subset(&bound)
            }));
            parts.extend(own);
        }
        G::Union { left, right } => {
            let (Some(left), Some(right)) = (whole(left), whole(right)) else {
                return false;
            };
            parts.push(union(left, right));
        }
        G::Graph { name, inner } => {
            let Some(inner) = whole(inner) else {
                return false;
            };
            parts.push(G::Graph {
                name: name.clone(),
                inner: Box::new(inner),
            });
        }
        // The keys of the groups are those of the rows.
        G::Project { inner, variables }
        | G::Group {
            inner, variables, ..
        } => {
            let Some(inner) = whole(inner) else {
                return false;
            };
            let given = in_scope(&inner);
            parts.push(G::Project {
                variables: variables
                    .iter()
                    .filter(|v| given.contains(*v))
                    .cloned()
                    .collect(),
                inner: Box::new(inner),
            });
        }
        G::Slice { .. } | G::Service { .. } => return false,
    }
    true
}

/// The join of `parts` under those of `tests` whose variables it binds in every row.
fn tested(parts: Vec<GraphPattern>, tests: Vec<Expression>) -> Option<GraphPattern> {
    let inner = cost::rejoin(parts)?;
    let bound = certain(&inner);
    let tests = tests.into_iter().filter(|t| {
        let mut read = HashSet::new();
        expression_variables(t, &mut read) && read.is_subset(&bound)
    });
    Some(match all_of(tests.collect()) {
        Some(expr) => GraphPattern::Filter {
            expr,
            inner: Box::new(inner),
        },
        None => inner,
    })
}

/// `values` joined to `p`, with the rows that pass `tests`. Where the spatial tests only read
/// what `p` binds before an `OPTIONAL`, a `MINUS` or a `BIND`, and these read nothing of
/// `values`, the join is made below them: the same rows, joined on the triples themselves.
fn joined_below(
    values: GraphPattern,
    p: GraphPattern,
    tests: Vec<Expression>,
) -> Option<GraphPattern> {
    use GraphPattern as G;
    // The pattern below the last of them, and what applies above it.
    let (below, bound) = match &p {
        G::LeftJoin { left, .. } | G::Minus { left, .. } => (left, certain(left)),
        G::Extend {
            inner,
            variable,
            expression,
        } if same_each_time(expression) => {
            let mut bound = in_scope(inner);
            bound.remove(variable);
            (inner, bound)
        }
        _ => {
            return Some(G::Filter {
                expr: all_of(tests)?,
                inner: Box::new(join(values, p)),
            });
        }
    };
    let own = in_scope(&p);
    let (inside, above): (Vec<_>, Vec<_>) = tests.into_iter().partition(|t| {
        let mut read = HashSet::new();
        expression_variables(t, &mut read)
            && read.iter().all(|v| bound.contains(v) || !own.contains(v))
    });
    if above.iter().any(|t| joins_two(&with_calls_named(t))) {
        return Some(G::Filter {
            expr: all_of(inside.into_iter().chain(above).collect())?,
            inner: Box::new(join(values, p)),
        });
    }
    let inside = Box::new(joined_below(values, (**below).clone(), inside)?);
    let p = match p {
        G::LeftJoin {
            right, expression, ..
        } => G::LeftJoin {
            left: inside,
            right,
            expression,
        },
        G::Minus { right, .. } => G::Minus {
            left: inside,
            right,
        },
        G::Extend {
            variable,
            expression,
            ..
        } => G::Extend {
            inner: inside,
            variable,
            expression,
        },
        p => p,
    };
    Some(match all_of(above) {
        Some(expr) => G::Filter {
            expr,
            inner: Box::new(p),
        },
        None => p,
    })
}

/// `test` with its calls of geometry functions named, as [`Rewriter::filter`] plans it.
fn with_calls_named(test: &Expression) -> Expression {
    let mut n = 0;
    let mut name = || {
        n += 1;
        Variable::new_unchecked(format!("_tripletrail_c{n}"))
    };
    calls_named(test, &mut name, &mut HashMap::new())
}

/// How many tests between two geometries are left in the FILTERs of `p`: those no join
/// answered, each evaluated for every pair.
fn pair_tests(p: &GraphPattern) -> usize {
    use GraphPattern as G;
    match p {
        G::Filter { expr, inner } => {
            let mut conjuncts = Vec::new();
            split_and(expr.clone(), &mut conjuncts);
            let own = conjuncts.iter().filter(|c| joins_two(&with_calls_named(c)));
            own.count() + pair_tests(inner)
        }
        G::Join { left, right }
        | G::LeftJoin { left, right, .. }
        | G::Lateral { left, right }
        | G::Union { left, right }
        | G::Minus { left, right } => pair_tests(left) + pair_tests(right),
        G::Graph { inner, .. }
        | G::Extend { inner, .. }
        | G::OrderBy { inner, .. }
        | G::Project { inner, .. }
        | G::Distinct { inner }
        | G::Reduced { inner }
        | G::Slice { inner, .. }
        | G::Group { inner, .. }
        | G::Service { inner, .. } => pair_tests(inner),
        G::Bgp { .. } | G::Path { .. } | G::Values { .. } => 0,
    }
}

/// Whether `test` is one the index can answer between the geometries of two variables.
fn joins_two(test: &Expression) -> bool {
    let mut found = Vec::new();
    plans(test, &mut found);
    found
        .iter()
        .any(|p| matches!(p.shape(), Some(Shape::Join { .. })))
}

/// Whether a conjunct of `e` is a test the index can answer between two geometries, stored or
/// computed.
pub(crate) fn is_pair_test(e: &Expression) -> bool {
    let mut conjuncts = Vec::new();
    split_and(e.clone(), &mut conjuncts);
    conjuncts.iter().any(|c| joins_two(&with_calls_named(c)))
}

/// `p` with the `BIND`s among its join operands applied after the join, where that gives the
/// same rows: `{ ?a … ?b … BIND(f(?a, ?b) AS ?m) ?a ex:name ?n }` binds `?m` last. A `BIND` of
/// one of `used` stays where it is, and so does one that gives a new value each time, such as
/// `BIND(STRUUID() AS ?id)`: after the join it would give one per joined row.
fn binds_last(p: GraphPattern, used: &HashSet<Variable>) -> GraphPattern {
    use GraphPattern as G;
    /// Takes the `BIND`s that can go above a join with `other` off `p`, innermost first.
    fn taken_off(
        p: G,
        other: &HashSet<Variable>,
        used: &HashSet<Variable>,
        out: &mut Vec<(Variable, Expression)>,
    ) -> G {
        let G::Extend {
            inner,
            variable,
            expression,
        } = p
        else {
            return p;
        };
        let mut read = HashSet::new();
        // What it reads must be bound by its own side, whatever the other one binds.
        let movable = !used.contains(&variable)
            && !other.contains(&variable)
            && same_each_time(&expression)
            && expression_variables(&expression, &mut read)
            && {
                let bound = certain(&inner);
                read.iter().all(|v| bound.contains(v) || !other.contains(v))
            };
        if !movable {
            return G::Extend {
                inner,
                variable,
                expression,
            };
        }
        let inner = taken_off(*inner, other, used, out);
        out.push((variable, expression));
        inner
    }
    let G::Join { left, right } = p else {
        return p;
    };
    let left = binds_last(*left, used);
    let right = binds_last(*right, used);
    let (in_left, in_right) = (in_scope(&left), in_scope(&right));
    let mut binds = Vec::new();
    let left = taken_off(left, &in_right, used, &mut binds);
    let right = taken_off(right, &in_left, used, &mut binds);
    let joined = G::Join {
        left: Box::new(left),
        right: Box::new(right),
    };
    binds
        .into_iter()
        .fold(joined, |inner, (variable, expression)| G::Extend {
            inner: Box::new(inner),
            variable,
            expression,
        })
}

/// The bytes a join on ids holds for `side` (#811): its rows, its geometries' boxes and the
/// sweep's entry for each.
fn side_bytes(side: &IdSide) -> usize {
    side.rows.ids.len() * size_of::<TermId>() + side.geometries.len() * GEOMETRY_BYTES
}

/// The memory a join on term ids counts for each geometry of a side: its box, and its place
/// in the sweep (#811). A context reading a side in parts sizes them with it.
pub const GEOMETRY_BYTES: usize = size_of::<SideGeometry>() + size_of::<Lazy<'static>>();

/// `side` under a `FILTER` of the `conjuncts` (but `join`) that read only variables `side`
/// binds, or `side` itself when none does (#784). Every row of the group passes them, so a
/// side read with them loses no row the group keeps; the group's FILTER still tests them.
fn narrowed(side: &GraphPattern, conjuncts: &[Expression], join: &Expression) -> GraphPattern {
    let scope = in_scope(side);
    let tests = conjuncts
        .iter()
        .filter(|c| *c != join)
        .filter(|c| {
            let mut vars = HashSet::new();
            expression_variables(c, &mut vars) && !vars.is_empty() && vars.is_subset(&scope)
        })
        .cloned()
        .reduce(|a, b| Expression::And(Box::new(a), Box::new(b)));
    match tests {
        Some(expr) => GraphPattern::Filter {
            expr,
            inner: Box::new(side.clone()),
        },
        None => side.clone(),
    }
}

/// The conjuncts of `e` (`a && b && c` as `[a, b, c]`).
fn split_and(e: Expression, out: &mut Vec<Expression>) {
    match e {
        Expression::And(a, b) => {
            split_and(*a, out);
            split_and(*b, out);
        }
        e => out.push(e),
    }
}

/// The variables bound in every row of `p`. Under-approximates.
fn certain(p: &GraphPattern) -> HashSet<Variable> {
    use GraphPattern as G;
    let term = |t: &TermPattern, out: &mut HashSet<Variable>| {
        if let TermPattern::Variable(v) = t {
            out.insert(v.clone());
        }
    };
    match p {
        G::Bgp { patterns } => {
            let mut out = HashSet::new();
            for t in patterns {
                term(&t.subject, &mut out);
                if let NamedNodePattern::Variable(v) = &t.predicate {
                    out.insert(v.clone());
                }
                term(&t.object, &mut out);
            }
            out
        }
        G::Path {
            subject, object, ..
        } => {
            let mut out = HashSet::new();
            term(subject, &mut out);
            term(object, &mut out);
            out
        }
        G::Join { left, right } | G::Lateral { left, right } => {
            let mut out = certain(left);
            out.extend(certain(right));
            out
        }
        G::LeftJoin { left, .. } | G::Minus { left, .. } => certain(left),
        G::Union { left, right } => {
            let right = certain(right);
            certain(left)
                .into_iter()
                .filter(|v| right.contains(v))
                .collect()
        }
        G::Graph { name, inner } => {
            let mut out = certain(inner);
            if let NamedNodePattern::Variable(v) = name {
                out.insert(v.clone());
            }
            out
        }
        G::Values {
            variables,
            bindings,
        } => variables
            .iter()
            .enumerate()
            .filter(|(i, _)| bindings.iter().all(|row| row[*i].is_some()))
            .map(|(_, v)| v.clone())
            .collect(),
        G::Project { inner, variables }
        | G::Group {
            inner, variables, ..
        } => {
            let inner = certain(inner);
            variables
                .iter()
                .filter(|v| inner.contains(*v))
                .cloned()
                .collect()
        }
        G::Filter { inner, .. }
        | G::Extend { inner, .. }
        | G::OrderBy { inner, .. }
        | G::Distinct { inner }
        | G::Reduced { inner }
        | G::Slice { inner, .. } => certain(inner),
        G::Service { .. } => HashSet::new(),
    }
}

fn in_scope(p: &GraphPattern) -> HashSet<Variable> {
    let mut out = HashSet::new();
    p.on_in_scope_variable(|v| {
        out.insert(v.clone());
    });
    out
}

/// The join operands of `p` connected to `var` through shared variables or blank nodes (the
/// triples in one BGP), and every name they reach.
fn component(p: &GraphPattern, var: &Variable) -> (Option<GraphPattern>, HashSet<cost::Name>) {
    let mut parts = Vec::new();
    cost::join_parts(p, &mut parts);
    let (taken, reached) = cost::connected(&parts, &HashSet::from([cost::var_name(var)]));
    let taken = parts
        .into_iter()
        .zip(taken)
        .filter(|(_, t)| *t)
        .map(|(p, _)| p)
        .collect();
    (cost::rejoin(taken), reached)
}

/// `p` without the join operands of `remove` (each taken out once).
fn without_parts(p: GraphPattern, remove: &[GraphPattern]) -> GraphPattern {
    let mut parts = Vec::new();
    cost::join_parts(&p, &mut parts);
    let mut gone = Vec::new();
    for r in remove {
        cost::join_parts(r, &mut gone);
    }
    parts.retain(|part| match gone.iter().position(|g| g == part) {
        Some(i) => {
            gone.swap_remove(i);
            false
        }
        None => true,
    });
    cost::rejoin(parts).unwrap_or_else(|| bgp(Vec::new()))
}

/// The join operands of `p` connected to `var`, or `None` if `other` is connected to it too
/// (then the two sides cannot be evaluated separately).
fn side(p: &GraphPattern, var: &Variable, other: &Variable) -> Option<GraphPattern> {
    let (side, reached) = component(p, var);
    if reached.contains(&cost::var_name(other)) {
        return None;
    }
    side
}

/// What binds `var` in a `GRAPH ?g { … }` of `p`, in that `GRAPH`, or `None` if `other` is
/// connected to it there by more than the graph.
fn side_in_graphs(p: &GraphPattern, var: &Variable, other: &Variable) -> Option<GraphPattern> {
    let mut parts = Vec::new();
    cost::join_parts(p, &mut parts);
    parts.into_iter().find_map(|part| match part {
        GraphPattern::Graph {
            name: name @ NamedNodePattern::Variable(_),
            inner,
        } if in_scope(&inner).contains(var) => Some(GraphPattern::Graph {
            name,
            inner: Box::new(side(&inner, var, other)?),
        }),
        _ => None,
    })
}

/// Whether `e` is a call of a geometry function (`geof:buffer`, `st:ST_Buffer`, ...) on
/// variables, constants and other such calls: the same value each time for the same row.
fn is_geometry_call(e: &Expression) -> bool {
    fn argument(e: &Expression) -> bool {
        match e {
            Expression::Variable(_) | Expression::Literal(_) | Expression::NamedNode(_) => true,
            e => is_geometry_call(e),
        }
    }
    let Expression::FunctionCall(f, args) = e else {
        return false;
    };
    custom(f).is_some_and(|iri| iri.starts_with(GEOF) || iri.starts_with(ST))
        && args.iter().all(argument)
}

/// `e` with each geometry function call that is a geometry of an indexable test, such as the
/// buffer in `geof:sfWithin(?w, geof:buffer(?r, 500, uom:metre))`, named by a variable of
/// `fresh`: the calls by their names in `out` (#1914).
fn calls_named(
    e: &Expression,
    fresh: &mut dyn FnMut() -> Variable,
    out: &mut HashMap<Variable, Expression>,
) -> Expression {
    use Expression as E;
    let mut call = |e: &Expression, tested: fn(&str) -> bool| match e {
        E::FunctionCall(f, args) if custom(f).is_some_and(tested) => {
            let named = args.iter().enumerate().map(|(i, a)| {
                let mut read = HashSet::new();
                if i < 2
                    && is_geometry_call(a)
                    && expression_variables(a, &mut read)
                    && !read.is_empty()
                {
                    let name = fresh();
                    out.insert(name.clone(), a.clone());
                    E::Variable(name)
                } else {
                    a.clone()
                }
            });
            E::FunctionCall(f.clone(), named.collect())
        }
        e => e.clone(),
    };
    match e {
        E::And(a, b) => {
            let a = calls_named(a, fresh, out);
            E::And(Box::new(a), Box::new(calls_named(b, fresh, out)))
        }
        E::Less(a, b) => E::Less(Box::new(call(a, is_distance)), b.clone()),
        E::LessOrEqual(a, b) => E::LessOrEqual(Box::new(call(a, is_distance)), b.clone()),
        E::Greater(a, b) => E::Greater(a.clone(), Box::new(call(b, is_distance))),
        E::GreaterOrEqual(a, b) => E::GreaterOrEqual(a.clone(), Box::new(call(b, is_distance))),
        e => call(e, |iri| {
            is_indexable_relation(iri)
                || matches!(
                    iri.strip_prefix(ST),
                    Some("ST_DWithin" | "ST_DWithinSphere")
                )
        }),
    }
}

/// Whether evaluating `p` once more gives the same rows: triples, paths, `VALUES`,
/// `BIND`s of constants and geometry functions, and tests and projections of those.
fn is_repeatable(p: &GraphPattern) -> bool {
    use GraphPattern as G;
    match p {
        G::Bgp { .. } | G::Path { .. } | G::Values { .. } => true,
        G::Join { left, right } => is_repeatable(left) && is_repeatable(right),
        G::Filter { expr, inner } => same_each_time(expr) && is_repeatable(inner),
        G::Project { inner, .. } | G::Distinct { inner } => is_repeatable(inner),
        G::Extend {
            inner, expression, ..
        } => {
            is_repeatable(inner)
                && (matches!(
                    expression,
                    Expression::Literal(_) | Expression::NamedNode(_)
                ) || is_geometry_call(expression))
        }
        _ => false,
    }
}

/// `p` with each `BIND` of a geometry function over only the join operands connected to what
/// it reads, joined to the others: the same rows, with the `BIND` on one side of the join
/// rather than over both. `BIND`s of anything else stay where they are.
fn binds_on_their_side(p: GraphPattern) -> GraphPattern {
    use GraphPattern as G;
    match p {
        G::Join { left, right } => G::Join {
            left: Box::new(binds_on_their_side(*left)),
            right: Box::new(binds_on_their_side(*right)),
        },
        G::Extend {
            inner,
            variable,
            expression,
        } => {
            let inner = binds_on_their_side(*inner);
            let mut read = HashSet::new();
            let mut parts = Vec::new();
            if is_geometry_call(&expression)
                && expression_variables(&expression, &mut read)
                && !read.is_empty()
            {
                cost::join_parts(&inner, &mut parts);
            }
            let (taken, _) = cost::connected(&parts, &read.iter().map(cost::var_name).collect());
            let (mut own, mut rest) = (Vec::new(), Vec::new());
            for (part, taken) in parts.into_iter().zip(taken) {
                if taken { &mut own } else { &mut rest }.push(part);
            }
            let free = rest.iter().all(|r| !in_scope(r).contains(&variable));
            match (cost::rejoin(own), cost::rejoin(rest)) {
                (Some(own), Some(rest)) if free => G::Join {
                    left: Box::new(G::Extend {
                        inner: Box::new(own),
                        variable,
                        expression,
                    }),
                    right: Box::new(rest),
                },
                _ => G::Extend {
                    inner: Box::new(inner),
                    variable,
                    expression,
                },
            }
        }
        p => p,
    }
}

/// Whether a sub-select or one of TripleTrail's own services, and nothing else, binds `var`
/// among the join operands of `p`: a centroid or a union that a sub-select computes, the cells
/// of a grid.
fn is_given(p: &GraphPattern, var: &Variable) -> bool {
    let mut parts = Vec::new();
    cost::join_parts(p, &mut parts);
    let mut binding = parts.iter().filter(|p| in_scope(p).contains(var));
    let gives = |p: &GraphPattern| match p {
        GraphPattern::Service {
            name: NamedNodePattern::NamedNode(name),
            ..
        } => BUILT_IN_SERVICES.contains(&name.as_str()),
        p => is_sub_select(p),
    };
    binding.next().is_some_and(gives) && binding.next().is_none()
}

/// The operands of `p` with the `BIND` of `var` among them applied last: the same rows, as
/// nothing else binds `var` (see [`is_computed`]).
fn bound_last(p: &GraphPattern, var: &Variable) -> Option<GraphPattern> {
    let mut parts = Vec::new();
    cost::join_parts(p, &mut parts);
    let at = parts
        .iter()
        .position(|p| matches!(p, GraphPattern::Extend { variable, .. } if variable == var))?;
    let GraphPattern::Extend {
        inner,
        variable,
        expression,
    } = parts.remove(at)
    else {
        return None;
    };
    cost::join_parts(&inner, &mut parts);
    Some(GraphPattern::Extend {
        inner: Box::new(cost::rejoin(parts)?),
        variable,
        expression,
    })
}

/// Whether a `BIND` of a geometry function, and nothing else, binds `var` in the group `p`.
fn is_computed(p: &GraphPattern, var: &Variable) -> bool {
    fn bound(p: &GraphPattern, var: &Variable) -> bool {
        match p {
            GraphPattern::Join { left, right } => bound(left, var) || bound(right, var),
            GraphPattern::Extend {
                inner,
                variable,
                expression,
            } => (variable == var && is_geometry_call(expression)) || bound(inner, var),
            _ => false,
        }
    }
    bound(p, var) && binders(p, var) == 1
}

/// Joins `first` (VALUES blocks) with the join operands of `inner`, left-deep, each next
/// operand chosen to share a variable with what is already joined. Evaluation then starts
/// from the candidates and every later join is keyed, instead of first building the
/// cartesian product of unconnected operands (such as the two geometry lookups of
/// `?a geo:sfIntersects ?b`) and only then meeting the candidates.
fn join_after(first: Vec<GraphPattern>, inner: GraphPattern) -> GraphPattern {
    fn operands(p: GraphPattern, out: &mut Vec<GraphPattern>) {
        match p {
            GraphPattern::Join { left, right } => {
                operands(*left, out);
                operands(*right, out);
            }
            GraphPattern::Bgp { patterns } if patterns.is_empty() => {}
            other => out.push(other),
        }
    }
    let mut rest = Vec::new();
    operands(inner, &mut rest);
    let mut scope = HashSet::new();
    let mut acc: Option<GraphPattern> = None;
    let mut push = |p: GraphPattern, scope: &mut HashSet<Variable>| {
        scope.extend(in_scope(&p));
        acc = Some(match acc.take() {
            None => p,
            Some(a) => join(a, p),
        });
    };
    for p in first {
        push(p, &mut scope);
    }
    while !rest.is_empty() {
        let i = rest
            .iter()
            .position(|p| in_scope(p).iter().any(|v| scope.contains(v)))
            .unwrap_or(0);
        let p = rest.remove(i);
        push(p, &mut scope);
    }
    acc.unwrap_or_else(|| bgp(Vec::new()))
}

fn bgp(patterns: Vec<TriplePattern>) -> GraphPattern {
    GraphPattern::Bgp { patterns }
}

/// The virtual property of a triple and the function computing it, if it has one.
fn virtual_function(t: &TriplePattern) -> Option<(&'static str, &'static str)> {
    let NamedNodePattern::NamedNode(p) = &t.predicate else {
        return None;
    };
    let name = p.as_str().strip_prefix(GEO)?;
    VIRTUAL.iter().copied().find(|(n, _)| *n == name)
}

/// The patterns beside a computed triple (`?f a ex:Class`): VALUES of the group and its other
/// triples, with the variables they bind.
struct Near {
    seeds: Option<GraphPattern>,
    patterns: Vec<TriplePattern>,
    scope: HashSet<Variable>,
}

impl Near {
    fn new(seeds: Option<GraphPattern>, patterns: Vec<TriplePattern>) -> Self {
        let mut scope = in_scope(&bgp(patterns.clone()));
        scope.extend(seeds.iter().flat_map(in_scope));
        Self {
            seeds,
            patterns,
            scope,
        }
    }
}

/// The triples `patterns`, joined to `near`.
fn near_bgp(near: Option<&Near>, patterns: Vec<TriplePattern>) -> GraphPattern {
    let Some(near) = near else {
        return bgp(patterns);
    };
    let all = bgp(near.patterns.iter().cloned().chain(patterns).collect());
    match &near.seeds {
        Some(seeds) => join(seeds.clone(), all),
        None => all,
    }
}

fn triple(s: TermPattern, p: &str, o: TermPattern) -> TriplePattern {
    TriplePattern {
        subject: s,
        predicate: NamedNodePattern::NamedNode(oxigraph::model::NamedNode::new_unchecked(p)),
        object: o,
    }
}

fn union(left: GraphPattern, right: GraphPattern) -> GraphPattern {
    GraphPattern::Union {
        left: Box::new(left),
        right: Box::new(right),
    }
}

fn join(left: GraphPattern, right: GraphPattern) -> GraphPattern {
    match (&left, &right) {
        (GraphPattern::Bgp { patterns }, _) if patterns.is_empty() => right,
        (_, GraphPattern::Bgp { patterns }) if patterns.is_empty() => left,
        _ => GraphPattern::Join {
            left: Box::new(left),
            right: Box::new(right),
        },
    }
}

/// What identifies a geometry in a join: its literal, or its term id in the store.
trait IndexKey {
    /// The key of an index entry, for joins against every indexed geometry (literals only).
    fn of_entry<'a>(index: &'a SpatialIndex, e: &'a crate::index::Entry) -> Option<&'a Self>;
}

impl IndexKey for Literal {
    fn of_entry<'a>(index: &'a SpatialIndex, e: &'a crate::index::Entry) -> Option<&'a Self> {
        Some(index.literal(e))
    }
}

impl IndexKey for u32 {
    fn of_entry<'a>(_: &'a SpatialIndex, _: &'a crate::index::Entry) -> Option<&'a Self> {
        None
    }
}

/// A side's rows grouped by geometry (by place in its sorted `geometries`), as one array of
/// row numbers with each geometry's run in it.
struct RowsByGeometry {
    starts: Vec<u32>,
    rows: Vec<u32>,
}

impl RowsByGeometry {
    fn new(side: &IdSide, threads: usize) -> Self {
        let n = side.geometries.len();
        let width = side.rows.width;
        let row_numbers: Vec<u32> = (0..side.rows.len() as u32).collect();
        // `geometries` is sorted by id: each row's geometry by binary search (u32::MAX for
        // a value that is not a geometry).
        let of_row = sweep::par_map(&row_numbers, threads, 4096, |&r| {
            let id = side.rows.ids[r as usize * width + side.geometry];
            side.geometries
                .binary_search_by_key(&id, |g| g.id)
                .map_or(u32::MAX, |i| i as u32)
        });
        let mut starts = vec![0u32; n + 1];
        for &g in &of_row {
            if g != u32::MAX {
                starts[g as usize + 1] += 1;
            }
        }
        for i in 0..n {
            starts[i + 1] += starts[i];
        }
        let mut next = starts.clone();
        let mut rows = vec![0u32; starts[n] as usize];
        for (r, &g) in of_row.iter().enumerate() {
            if g != u32::MAX {
                rows[next[g as usize] as usize] = r as u32;
                next[g as usize] += 1;
            }
        }
        Self { starts, rows }
    }

    fn of(&self, geometry: u32) -> &[u32] {
        let g = geometry as usize;
        &self.rows[self.starts[g] as usize..self.starts[g + 1] as usize]
    }
}

/// The rows of a side whose geometry is empty, by geometry, for the ones that pass `tests`.
fn empty_rows(side: &IdSide, tests: &[&Plan]) -> Vec<(Arc<Geom>, Vec<usize>)> {
    let mut rows: HashMap<TermId, Vec<usize>> = HashMap::new();
    for (r, row) in side.rows.ids.chunks_exact(side.rows.width).enumerate() {
        let id = row[side.geometry];
        // Neither empty geometries nor values that are none are among the side's geometries.
        if side.geometries.binary_search_by_key(&id, |g| g.id).is_err() {
            rows.entry(id).or_default().push(r);
        }
    }
    rows.into_iter()
        .filter_map(|(id, rows)| Some(((side.load)(id)?, rows)))
        .filter(|(g, _)| {
            g.geometry.bounding_rect().is_none() && tests.iter().all(|p| p.accepts_one(g))
        })
        .collect()
}

impl IndexKey for TermId {
    fn of_entry<'a>(_: &'a SpatialIndex, _: &'a crate::index::Entry) -> Option<&'a Self> {
        None
    }
}

/// The parsed geometries of literals, on every core; those that are not geometries, or are
/// empty, are dropped: they are not in the index and meet nothing.
fn parsed<'a>(
    ctx: &dyn SpatialContext,
    literals: impl Iterator<Item = &'a Literal>,
) -> Vec<(Literal, Arc<Geom>)> {
    let literals: Vec<&Literal> = literals.collect();
    let threads = tripletrail_store::par::query_threads();
    sweep::par_map(&literals, threads, 1024, |l| {
        let g = ctx.geometry(l)?;
        g.geometry.bounding_rect()?;
        Some(((*l).clone(), g))
    })
    .into_iter()
    .flatten()
    .collect()
}

/// The rows of a join block: its `VALUES` rows, or those of the unions and joins of `VALUES`
/// that [`pairs_block`] writes. A table of term ids (a join on ids) counts as none: it has
/// its own cap when it is made, not the blocks' budget.
fn block_rows(p: &GraphPattern) -> usize {
    match p {
        GraphPattern::Values { bindings, .. } => bindings.len(),
        GraphPattern::Union { left, right } => block_rows(left).saturating_add(block_rows(right)),
        GraphPattern::Join { left, right } => block_rows(left).saturating_mul(block_rows(right)),
        _ => 0,
    }
}

/// The most pairs whose block of `VALUES` may fit the query memory `budget` (#1688): it holds a
/// term or two a row, and is copied on its way to the evaluator.
fn most_values(budget: usize) -> usize {
    budget / (VALUES_COPIES * size_of::<Option<GroundTerm>>())
}

/// Candidates of an index nested loop collected before they are tested: their pairs are fewer
/// (#1688).
const PROBED_AT_ONCE: usize = 1 << 20;

/// The memory counted for a distance a join on term ids gives a row: a literal of about 20
/// characters (#1016).
const DISTANCE_BYTES: usize = size_of::<Term>() + 24;

/// What [`Rewriter::pairs_on_ids`] found.
enum Pairs {
    /// This many pairs of geometries, and of their rows.
    Found {
        pairs: usize,
        rows: usize,
    },
    /// More rows than the query memory has room for.
    PastRoom,
    /// More than a table holds ([`MAX_TABLE_IDS`]): the join is made another way.
    TooMany,
    Cancelled,
}

/// Whether `p` is a sub-select.
pub fn is_sub_select(p: &GraphPattern) -> bool {
    use GraphPattern as G;
    matches!(
        p,
        G::Project { .. } | G::Distinct { .. } | G::Reduced { .. } | G::Slice { .. }
    )
}

/// Whether an operand of the joins of `p` is neither triples nor a sub-select.
fn has_lookup(p: &GraphPattern) -> bool {
    match p {
        GraphPattern::Join { left, right } => has_lookup(left) || has_lookup(right),
        GraphPattern::Bgp { .. } => false,
        p => !is_sub_select(p),
    }
}

/// The most patterns [`branches`] gives.
const MAX_BRANCHES: usize = 8;

/// `p` as patterns that together give its rows, one for each branch of the `UNION`s among its
/// join operands: a feature's geometry is looked up in one of several ways (#2439), each of
/// them triples.
fn branches(p: &GraphPattern) -> Vec<GraphPattern> {
    fn expand(p: &GraphPattern) -> Vec<GraphPattern> {
        match p {
            GraphPattern::Join { left, right } => {
                let (left, right) = (expand(left), expand(right));
                if left.len() * right.len() > MAX_BRANCHES {
                    return vec![p.clone()];
                }
                left.iter()
                    .flat_map(|l| right.iter().map(|r| join(l.clone(), r.clone())))
                    .collect()
            }
            GraphPattern::Union { left, right } => {
                let mut out = expand(left);
                out.extend(expand(right));
                out
            }
            p => vec![p.clone()],
        }
    }
    expand(p)
}

/// `p` without the `MINUS` that is one of its join operands, when that takes the rows with some
/// values of one variable away (the features with a default geometry): the variable, and the
/// triples that give those values.
fn without_minus(p: &GraphPattern) -> Option<(GraphPattern, Variable, GraphPattern)> {
    let mut parts = Vec::new();
    cost::join_parts(p, &mut parts);
    let at = parts
        .iter()
        .position(|p| matches!(p, GraphPattern::Minus { .. }))?;
    let GraphPattern::Minus { left, right } = parts.remove(at) else {
        return None;
    };
    let kept = certain(&left);
    let mut shared = in_scope(&right)
        .into_iter()
        .filter(|v| in_scope(&left).contains(v));
    let (v, None) = (shared.next()?, shared.next()) else {
        return None;
    };
    if !kept.contains(&v) || !matches!(*right, GraphPattern::Bgp { .. }) {
        return None;
    }
    cost::join_parts(&left, &mut parts);
    Some((cost::rejoin(parts)?, v, *right))
}

/// [`SpatialContext::side_ids_each`] for a side that may look geometries up in several ways: a
/// part or more for each of its [`branches`], with the same columns, `unread` ones left out.
/// A branch that is more than triples is read as a sub-select.
fn side_each(
    ctx: &dyn SpatialContext,
    unread: &HashSet<Variable>,
    (side, var): (&GraphPattern, &Variable),
    bytes: usize,
    each: &mut dyn FnMut(IdSide) -> bool,
) -> Option<bool> {
    let (tests, inner) = match side {
        GraphPattern::Filter { expr, inner } => (Some(expr), &**inner),
        p => (None, p),
    };
    if matches!(inner, GraphPattern::Extend { .. }) || !has_lookup(inner) {
        return ctx.side_ids_each(side, var, bytes, each);
    }
    let mut columns: Vec<Variable> = in_scope(inner).difference(unread).cloned().collect();
    columns.sort_by(|x, y| x.as_str().cmp(y.as_str()));
    let geometry = columns.iter().position(|v| v == var)?;
    for branch in branches(inner) {
        let (branch, without) = match without_minus(&branch) {
            Some((branch, v, gone)) if columns.contains(&v) => {
                let mut ids = HashSet::new();
                ctx.side_ids_each(&gone, &v, bytes, &mut |side| {
                    ids.extend(side.rows.rows().map(|r| r[side.geometry]));
                    true
                })?;
                (branch, Some((v, ids)))
            }
            _ => (branch, None),
        };
        let branch = if has_lookup(&branch) {
            GraphPattern::Project {
                inner: Box::new(branch),
                variables: columns.clone(),
            }
        } else {
            branch
        };
        let branch = match tests {
            Some(expr) => GraphPattern::Filter {
                expr: expr.clone(),
                inner: Box::new(branch),
            },
            None => branch,
        };
        let mut other_columns = false;
        let go_on = ctx.side_ids_each(&branch, var, bytes, &mut |side| {
            let at: Option<Vec<usize>> = columns
                .iter()
                .map(|c| side.variables.iter().position(|v| v == c))
                .collect();
            let Some(at) = at else {
                other_columns = true;
                return false;
            };
            let gone = without
                .as_ref()
                .and_then(|(v, ids)| Some((columns.iter().position(|c| c == v)?, ids)));
            let rows = side
                .rows
                .rows()
                .filter(|r| gone.is_none_or(|(c, ids)| !ids.contains(&r[at[c]])));
            each(IdSide {
                variables: columns.clone(),
                rows: IdRows {
                    width: at.len(),
                    ids: rows.flat_map(|r| at.iter().map(|&i| r[i])).collect(),
                },
                geometry,
                ..side
            })
        })?;
        if other_columns {
            return None;
        }
        if !go_on {
            return Some(false);
        }
    }
    Some(true)
}

/// Whether a sub-select is an operand of the joins of `p`.
fn has_sub_select(p: &GraphPattern) -> bool {
    match p {
        GraphPattern::Join { left, right } => has_sub_select(left) || has_sub_select(right),
        p => is_sub_select(p),
    }
}

/// Above this many bytes of terms, pairs are written per geometry (see [`pairs_block`]).
const MAX_PAIRS_BYTES: usize = 64 << 20;

/// The rows a side of a join gives for one of its geometries, and the bytes of their terms.
struct GeometryRows {
    rows: Vec<Vec<Option<GroundTerm>>>,
    bytes: usize,
}

impl GeometryRows {
    fn new(rows: Vec<Vec<Option<GroundTerm>>>) -> Self {
        let bytes = rows.iter().map(|r| row_bytes(r)).sum();
        Self { rows, bytes }
    }
}

/// The bytes a row of `VALUES` holds.
fn row_bytes(row: &[Option<GroundTerm>]) -> usize {
    let text = |t: &Option<GroundTerm>| match t {
        Some(GroundTerm::NamedNode(n)) => n.as_str().len(),
        Some(GroundTerm::Literal(l)) => l.value().len() + l.datatype().as_str().len(),
        _ => 0,
    };
    size_of::<Vec<Option<GroundTerm>>>() + size_of_val(row) + row.iter().map(text).sum::<usize>()
}

/// The pairs of geometries passing a two-variable test, as numbers of the distinct geometries of
/// each side, with the rows that side gives for them.
struct PairedRows {
    sides: [Vec<GeometryRows>; 2],
    pairs: Vec<[usize; 2]>,
}

impl PairedRows {
    fn new(
        pairs: &[(&Literal, &Literal)],
        rows_of: impl Fn(usize, &Literal) -> Vec<Vec<Option<GroundTerm>>>,
    ) -> Self {
        // Geometries are told apart by where they are: a hash or a comparison per pair would
        // read the text of a large one again each time.
        let mut seen: [HashMap<*const Literal, usize>; 2] = [HashMap::new(), HashMap::new()];
        let mut sides = [Vec::new(), Vec::new()];
        let mut number = |side: usize, l: &Literal| {
            *seen[side].entry(std::ptr::from_ref(l)).or_insert_with(|| {
                sides[side].push(GeometryRows::new(rows_of(side, l)));
                sides[side].len() - 1
            })
        };
        let pairs = pairs
            .iter()
            .map(|&(a, b)| [number(0, a), number(1, b)])
            .collect();
        Self { sides, pairs }
    }

    /// The rows of all pairs.
    fn count(&self) -> usize {
        let [a, b] = &self.sides;
        self.pairs
            .iter()
            .map(|&[x, y]| a[x].rows.len() * b[y].rows.len())
            .sum()
    }

    /// The bytes of one row per pair of rows, both sides' terms in each.
    fn flat_bytes(&self) -> usize {
        let [a, b] = &self.sides;
        self.pairs
            .iter()
            .map(|&[x, y]| a[x].bytes * b[y].rows.len() + b[y].bytes * a[x].rows.len())
            .sum()
    }

    /// The bytes with the rows of each geometry of `side` written once.
    fn grouped_bytes(&self, side: usize) -> usize {
        let keys: usize = self.sides[side].iter().map(|r| r.bytes).sum();
        let values: usize = self
            .pairs
            .iter()
            .map(|p| self.sides[1 - side][p[1 - side]].bytes)
            .sum();
        keys + values
    }
}

/// `pairs` as `VALUES (?a ?b) { ... }`, `variables` those of each side's rows. When a geometry is
/// in many pairs and its rows are large (a country polygon containing 30,000 tracks), every row
/// would hold its own copy of its literal: gigabytes for 400 kB polygons. They are then written
/// once per geometry instead, as the union over the geometries of one side of `VALUES ?a { g }
/// VALUES ?b { its matches }`: the same solutions. `None`, before anything is written, when the
/// block does not fit the query memory `budget` either way.
fn pairs_block(
    variables: [Vec<Variable>; 2],
    pairs: &PairedRows,
    budget: Option<usize>,
) -> Option<GraphPattern> {
    let past = |bytes: usize| budget.is_some_and(|b| bytes.saturating_mul(VALUES_COPIES) > b);
    let flat = pairs.flat_bytes();
    let grouped = [pairs.grouped_bytes(0), pairs.grouped_bytes(1)];
    let key = usize::from(grouped[1] < grouped[0]);
    let once = grouped[key];
    if !past(flat) && (flat <= MAX_PAIRS_BYTES || flat <= once.saturating_mul(2)) {
        let mut bindings = Vec::with_capacity(pairs.count());
        for &[x, y] in &pairs.pairs {
            for a in &pairs.sides[0][x].rows {
                for b in &pairs.sides[1][y].rows {
                    bindings.push(a.iter().chain(b).cloned().collect());
                }
            }
        }
        let [a, b] = variables;
        return Some(GraphPattern::Values {
            variables: a.into_iter().chain(b).collect(),
            bindings,
        });
    }
    if past(once) {
        return None;
    }
    // The matches of each key geometry.
    let mut matches: Vec<Vec<usize>> = vec![Vec::new(); pairs.sides[key].len()];
    for p in &pairs.pairs {
        matches[p[key]].push(p[1 - key]);
    }
    let mut branches: Vec<GraphPattern> = pairs.sides[key]
        .iter()
        .zip(matches)
        .map(|(k, values)| GraphPattern::Join {
            left: Box::new(GraphPattern::Values {
                variables: variables[key].clone(),
                bindings: k.rows.clone(),
            }),
            right: Box::new(GraphPattern::Values {
                variables: variables[1 - key].clone(),
                bindings: values
                    .into_iter()
                    .flat_map(|v| pairs.sides[1 - key][v].rows.iter().cloned())
                    .collect(),
            }),
        })
        .collect();
    // A balanced union: no deep recursion over thousands of branches.
    while branches.len() > 1 {
        let mut next = Vec::with_capacity(branches.len().div_ceil(2));
        let mut it = branches.into_iter();
        while let Some(left) = it.next() {
            next.push(match it.next() {
                Some(right) => GraphPattern::Union {
                    left: Box::new(left),
                    right: Box::new(right),
                },
                None => left,
            });
        }
        branches = next;
    }
    Some(branches.pop().unwrap_or_else(|| GraphPattern::Values {
        variables: variables.into_iter().flatten().collect(),
        bindings: Vec::new(),
    }))
}

/// [`pairs_block`] of the geometries alone.
fn pairs_pattern(
    (probe_var, other_var): (&Variable, &Variable),
    pairs: &[(&Literal, &Literal)],
    budget: Option<usize>,
) -> Option<GraphPattern> {
    let one = |_, l: &Literal| vec![vec![Some(GroundTerm::Literal(l.clone()))]];
    pairs_block(
        [vec![probe_var.clone()], vec![other_var.clone()]],
        &PairedRows::new(pairs, one),
        budget,
    )
}

/// A spatial join on term ids that runs longer than this logs each step to standard error as
/// the step ends, so that a join cut off by its timeout still says where its time went (#340).
const SLOW_JOIN: Duration = Duration::from_secs(5);

/// Logs a step of a join that started at `start`, once the join is slow (see [`SLOW_JOIN`]).
fn note_slow(start: Instant, step: impl FnOnce() -> String) {
    let elapsed = start.elapsed();
    if elapsed >= SLOW_JOIN {
        tripletrail_geo::messages::warning(format_args!(
            "tripletrail-spatial: slow join, at {:.1} s: {}",
            elapsed.as_secs_f64(),
            step()
        ));
    }
}

/// The slow-join line of a side the context did not read on term ids: cut off by the
/// query's timeout, or not offered (too large to hold, say), when the join goes another way.
fn side_not_read(var: &Variable, cancelled: bool) -> String {
    if cancelled {
        format!("cut off while reading side {var}")
    } else {
        format!("side {var} not read on term ids; joined another way")
    }
}

/// How a join refines its candidate pairs (see [`sweep_lazy`]).
#[derive(Clone, Copy)]
struct Refine<'a> {
    /// Parses a geometry of the probe side, kept for the next pairs and queries.
    load_probe: &'a (dyn Fn(TermId) -> Option<Arc<Geom>> + Send + Sync),
    /// Parses a geometry of the other side, not kept.
    read_other: &'a (dyn Fn(TermId) -> Option<Arc<Geom>> + Send + Sync),
    /// The join's test, probe geometry first: the value of its function for a pair that
    /// passes (its distance, say), `None` for one that does not.
    test: &'a (dyn Fn(&Geom, &Geom) -> Option<f64> + Sync),
    cancelled: &'a (dyn Fn() -> bool + Sync),
    /// When the join started, for [`note_slow`].
    started: Instant,
    /// The pairs the join may still find.
    room: &'a PairRoom,
}

/// How many pairs a join may find: it stops at the first ones past `limit`, before they take
/// the memory (#1688).
struct PairRoom {
    limit: usize,
    found: std::sync::atomic::AtomicUsize,
}

impl PairRoom {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            found: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn add(&self, pairs: usize) {
        self.found
            .fetch_add(pairs, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether more pairs than the limit were found.
    fn is_past(&self) -> bool {
        self.found.load(std::sync::atomic::Ordering::Relaxed) > self.limit
    }
}

/// Candidate pairs a join collects at most before testing them (16 bytes each while
/// sweeping, 8 after). Beyond, the probe side is split in two along x and each half is swept
/// again (#340); only a single probe geometry with more candidates than this tests its pairs
/// as the sweep finds them, keeping every parsed geometry until the join ends.
const MAX_CANDIDATES: usize = 64 << 20;

/// [`MAX_CANDIDATES`] within a query memory (#1688): the candidates then take at most about an
/// eighth of it (some 32 bytes each as they are put together), but 1 Mi of them are always held.
fn max_candidates(budget: Option<usize>) -> usize {
    budget.map_or(MAX_CANDIDATES, |b| {
        (b / (8 * 32)).clamp(1 << 20, MAX_CANDIDATES)
    })
}

/// A pair `(probe at, other at, value)` that passes a join's test, with the value of its
/// function (see [`Refine::test`]).
type Found = (u32, u32, f64);

/// The pairs `(probe at, other at, value)` of geometries whose boxes meet (the probe's grown
/// by `margin`) and that pass the test, in that order. `None` when cancelled, or past [`Refine::room`].
///
/// The sweep only reads boxes and the probe side's geometries (the smaller side): a pair is
/// a candidate when a part of the probe (a point, or a segment of a line) comes near the
/// other's box, which a long line's box alone overstates. The candidates are then tested
/// grouped by the other side's geometry, in id order, on every core: each of those is read
/// once, in about the order the store keeps them, and not kept (#2). Reading them as the
/// sweep met them read the landuse polygons of OSM Europe at random and kept every one of
/// them in memory, which left too little for the page cache.
#[allow(clippy::too_many_arguments)]
fn sweep_lazy(
    margin: Margin,
    crosses_crs: bool,
    probe: &[Lazy<'_>],
    other: &[Lazy<'_>],
    threads: usize,
    accepts: &(dyn Fn(&Lazy<'_>, &Lazy<'_>) -> bool + Sync),
    refine: &Refine<'_>,
    max_candidates: usize,
) -> Option<Vec<Found>> {
    // Where a geometry is swept: in the coordinates of its own CRS (a geographic one in the
    // lon/lat frame, key `None`), where its parts refine the candidates. For a test with no
    // margin between geometries of several CRSs, a projected one goes into the frame by the
    // box the store saved for it there instead (#669), so that every CRS meets every other
    // in one sweep. A distance is measured in a CRS's own metres, so it stays in its CRS.
    fn space(g: &SideGeometry) -> Option<&str> {
        match &g.crs {
            Crs::Other(iri) => Some(iri.as_str()),
            _ => None,
        }
    }
    let first = probe.first().or(other.first()).map(|l| space(l.geometry));
    let mixed = probe
        .iter()
        .chain(other)
        .any(|l| Some(space(l.geometry)) != first);
    let framed = crosses_crs && mixed && matches!(margin, Margin::None);
    let home = |g: &SideGeometry| match &g.crs {
        Crs::Other(_) if framed && g.frame.is_some() => (None, g.frame),
        Crs::Other(iri) => (Some(iri.clone()), None),
        _ => (None, None),
    };
    let corners = |b: AABB<[f64; 2]>| (b.lower(), b.upper());
    let mut spaces: BTreeMap<Option<String>, (Side<'_, '_>, Side<'_, '_>)> = BTreeMap::new();
    for l in probe {
        let g = l.geometry;
        let (key, in_frame) = home(g);
        // A box in the frame has no margin (see `framed`).
        let bbox = match in_frame {
            Some(f) => Margin::None.around(&Crs::Crs84, f),
            None => margin.around(&g.crs, g.bbox),
        };
        let (side, _) = spaces.entry(key).or_default();
        side.0.push(l);
        side.1.push(corners(bbox));
    }
    // In id order in every space, as `Join::test_grouped` needs. A geometry in another space
    // than the probes' is swept with its box as their space sees it, when the test can hold
    // between them (#525): transformed, unless both are in the frame.
    for l in other {
        let g = l.geometry;
        let (own, in_frame) = home(g);
        for (key, (_, side)) in spaces.iter_mut() {
            let bbox = if *key == own {
                Some(match in_frame {
                    Some(f) => Margin::None.around(&Crs::Crs84, f),
                    None => margin.other_side().around(&g.crs, g.bbox),
                })
            } else if crosses_crs {
                let to = key
                    .as_ref()
                    .map_or(Crs::Crs84, |iri| Crs::Other(iri.clone()));
                margin.around_in(&g.crs, g.bbox, &to)
            } else {
                None
            };
            if let Some(bbox) = bbox {
                side.0.push(l);
                side.1.push(corners(bbox));
            }
        }
    }
    let join = Join {
        frame: false,
        margin,
        threads,
        accepts,
        refine,
        max_candidates,
    };
    let mut out = Vec::new();
    for (key, (probe, other)) in spaces {
        let join = Join {
            frame: key.is_none(),
            ..join
        };
        out.extend(join.pairs(probe, &other)?);
    }
    // In the same order whichever worker tested which pair.
    out.sort_unstable_by_key(|&(p, o, _)| (p, o));
    Some(out)
}

/// The geometries of one side of a join in one coordinate space, and their boxes.
type Side<'a, 's> = (Vec<&'a Lazy<'s>>, Vec<sweep::Bbox>);

/// One join of [`sweep_lazy`], in one coordinate space at a time.
#[derive(Clone, Copy)]
struct Join<'r> {
    /// The space is the lon/lat frame: a projected probe's coordinates are not in it.
    frame: bool,
    margin: Margin,
    threads: usize,
    accepts: &'r (dyn Fn(&Lazy<'_>, &Lazy<'_>) -> bool + Sync),
    refine: &'r Refine<'r>,
    max_candidates: usize,
}

impl Join<'_> {
    /// The pairs of `probe` and `other` that pass the test (`None` when cancelled, or when
    /// there are more than the join has room for).
    fn pairs(&self, probe: Side<'_, '_>, other: &Side<'_, '_>) -> Option<Vec<Found>> {
        let refine = self.refine;
        let ((pl, pb), (ol, ob)) = (probe, other);
        let near = |i: usize, j: usize| {
            if (refine.cancelled)() {
                return false;
            }
            let p = pl[i];
            // A projected probe swept in the frame: its parts are not in the frame's
            // coordinates, so its box alone tells.
            if self.frame && !p.geometry.crs.is_geographic() {
                return true;
            }
            p.geom(refine.load_probe)
                .is_some_and(|g| reaches(self.margin, &p.geometry.crs, &g.geometry, &ob[j]))
        };
        let candidates = sweep::join_until(
            &pb,
            ob,
            self.threads,
            self.max_candidates,
            &near,
            refine.cancelled,
        );
        let swept = |what: String| {
            note_slow(refine.started, || {
                format!(
                    "{} probes swept against {} geometries: {what}",
                    pl.len(),
                    ol.len()
                )
            })
        };
        if let Some(candidates) = candidates {
            swept(format!("{} candidates", candidates.len()));
            let n = candidates.len();
            let found = self.test_grouped(&pl, ol, candidates);
            note_slow(refine.started, || {
                format!("{n} candidates tested, {} pairs", found.len())
            });
            return (!refine.room.is_past()).then_some(found);
        }
        if (refine.cancelled)() {
            return None;
        }
        swept(format!("more than {} candidates", self.max_candidates));
        if pl.len() > 1 {
            // Too many candidates to hold: the probes in two halves along x, each swept
            // again against the other side's geometries within its reach along x. A probe is
            // in one half only, so no pair is found twice.
            let mut order: Vec<usize> = (0..pl.len()).collect();
            let centre = |b: &sweep::Bbox| b.0[0] + b.1[0];
            order.sort_unstable_by(|&a, &b| centre(&pb[a]).total_cmp(&centre(&pb[b])));
            let (left, right) = order.split_at(order.len() / 2);
            let mut found = Vec::new();
            for part in [left, right] {
                let probe: Side<'_, '_> = (
                    part.iter().map(|&i| pl[i]).collect(),
                    part.iter().map(|&i| pb[i]).collect(),
                );
                let (lo, hi) = probe
                    .1
                    .iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), b| {
                        (lo.min(b.0[0]), hi.max(b.1[0]))
                    });
                // In id order still, as the tests by the other side's geometry need.
                let near: Side<'_, '_> = ol
                    .iter()
                    .zip(ob)
                    .filter(|(_, b)| b.0[0] <= hi && lo <= b.1[0])
                    .map(|(&l, &b)| (l, b))
                    .unzip();
                found.extend(self.pairs(probe, &near)?);
            }
            return Some(found);
        }
        // One probe with too many candidates: each pair is tested as the sweep finds it.
        let found = sweep::join_until(
            &pb,
            ob,
            self.threads,
            refine.room.limit,
            &|i, j| (self.accepts)(pl[i], ol[j]),
            refine.cancelled,
        );
        let Some(found) = found else {
            if !(refine.cancelled)() {
                refine.room.add(refine.room.limit.saturating_add(1));
            }
            return None;
        };
        refine.room.add(found.len());
        if refine.room.is_past() {
            return None;
        }
        // With the values of the test, the other geometry read again.
        let mut out = Vec::with_capacity(found.len());
        for (i, j) in found {
            let (p, o) = (pl[i], ol[j]);
            if let (Some(g), Some(other_geom)) = (
                p.geom(refine.load_probe),
                (refine.read_other)(o.geometry.id),
            ) && let Some(v) = (refine.test)(g, &other_geom)
            {
                out.push((p.at, o.at, v));
            }
        }
        Some(out)
    }

    /// Tests the candidate pairs `(probe, other)` grouped by the other side's geometry, in id
    /// order (`other` is sorted by id), on every core.
    fn test_grouped(
        &self,
        pl: &[&Lazy<'_>],
        ol: &[&Lazy<'_>],
        candidates: Vec<(usize, usize)>,
    ) -> Vec<Found> {
        let (refine, threads) = (self.refine, self.threads);
        let mut candidates: Vec<(u32, u32)> = candidates
            .into_iter()
            .map(|(i, j)| (j as u32, i as u32))
            .collect();
        candidates.sort_unstable();
        // Runs of one geometry of the other side, handed out in chunks of about even size.
        let chunk = candidates.len().div_ceil(threads.max(1) * 16).max(1024);
        let mut cuts = vec![0];
        while let Some(&last) = cuts.last() {
            let mut end = (last + chunk).min(candidates.len());
            while end < candidates.len() && candidates[end].0 == candidates[end - 1].0 {
                end += 1;
            }
            if end == last {
                break;
            }
            cuts.push(end);
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut found = Vec::new();
            loop {
                let c = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if c + 1 >= cuts.len() || (refine.cancelled)() || refine.room.is_past() {
                    return found;
                }
                let before = found.len();
                let part = &candidates[cuts[c]..cuts[c + 1]];
                for run in part.chunk_by(|x, y| x.0 == y.0) {
                    let o = ol[run[0].0 as usize];
                    let Some(other_geom) = (refine.read_other)(o.geometry.id) else {
                        continue;
                    };
                    for &(_, i) in run {
                        let p = pl[i as usize];
                        if let Some(g) = p.geom(refine.load_probe)
                            && let Some(v) = (refine.test)(g, &other_geom)
                        {
                            found.push((p.at, o.at, v));
                        }
                    }
                }
                refine.room.add(found.len() - before);
            }
        };
        // On the query pool (#728), which keeps the query's CRS setting (#564).
        let parts: Vec<Vec<Found>> = if threads <= 1 || cuts.len() <= 2 {
            vec![work()]
        } else {
            tripletrail_store::par::workers(threads.min(cuts.len() - 1), work)
        };
        parts.into_iter().flatten().collect()
    }
}

/// Whether a part of `g` (a point, or a segment of a line) comes within `margin` of the box
/// `other`. A geometry with an area (or a part of one) may meet the box anywhere inside, so
/// it always does when its own box does.
fn reaches(margin: Margin, crs: &Crs, g: &geo::Geometry<f64>, other: &sweep::Bbox) -> bool {
    use geo::Geometry as G;
    let meets = |x0: f64, y0: f64, x1: f64, y1: f64| {
        let b = margin.around(crs, [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]);
        let (lo, hi) = (b.lower(), b.upper());
        lo[0] <= other.1[0] && other.0[0] <= hi[0] && lo[1] <= other.1[1] && other.0[1] <= hi[1]
    };
    let line = |ls: &geo::LineString<f64>| match ls.0.as_slice() {
        [p] => meets(p.x, p.y, p.x, p.y),
        _ => ls
            .lines()
            .any(|l| meets(l.start.x, l.start.y, l.end.x, l.end.y)),
    };
    match g {
        G::Point(p) => meets(p.x(), p.y(), p.x(), p.y()),
        G::MultiPoint(m) => m.iter().any(|p| meets(p.x(), p.y(), p.x(), p.y())),
        G::Line(l) => meets(l.start.x, l.start.y, l.end.x, l.end.y),
        G::LineString(ls) => line(ls),
        G::MultiLineString(m) => m.iter().any(line),
        G::GeometryCollection(c) => c.iter().any(|g| reaches(margin, crs, g, other)),
        _ => true,
    }
}

/// Where [`sweep_pairs`] sweeps a probe against the index's geometries.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place<'a> {
    /// The frame tree: its geometries of every CRS, or of the probes' CRSs.
    Frame,
    /// The frame tree's geometries of one CRS, by its position in
    /// [`SpatialIndex::frame_spaces`] (a distance across CRSs: see [`Plan::frame_per_crs`]).
    FrameOf(usize),
    /// The tree of a CRS without frame boxes.
    Own(&'a str),
}

/// The pairs of `probe` and `other` (every indexed geometry when `None`) whose boxes meet
/// and that pass `accepts`, at most `limit`; `probe_entries`: the index's entries of the
/// probes, in order, when they are every indexed geometry. `None` when cancelled.
#[allow(clippy::too_many_arguments)]
fn sweep_pairs<'a, K: IndexKey + Sync>(
    index: &'a SpatialIndex,
    plan: &Plan,
    probe: &'a [(K, Arc<Geom>)],
    probe_entries: Option<&[&crate::index::Entry]>,
    other: Option<&'a [(K, Arc<Geom>)]>,
    limit: usize,
    accepts: &(dyn Fn(&Geom, &Geom) -> bool + Sync),
) -> Option<Vec<(&'a K, &'a K)>> {
    type Side<'a, K> = (Vec<(&'a K, &'a Arc<Geom>)>, Vec<sweep::Bbox>);
    let threads = tripletrail_store::par::query_threads();
    let space = |crs: &Crs| match crs {
        Crs::Other(iri) => Some(iri.clone()),
        _ => None,
    };
    let boxed = |g: &Geom, margin: Margin| {
        let envelope = margin.envelope(g)?;
        Some((envelope.lower(), envelope.upper()))
    };
    let corners = |b: AABB<[f64; 2]>| (b.lower(), b.upper());
    let margin = plan.margin;
    let mut spaces: BTreeMap<Option<String>, (Crs, Side<'a, K>, Side<'a, K>)> = BTreeMap::new();
    let mut placed_spaces: BTreeMap<Place<'a>, (Crs, Side<'a, K>, Side<'a, K>)> = BTreeMap::new();
    match other {
        Some(items) => {
            // Two sets of geometries, none from the index: swept in the probes' own
            // coordinate spaces.
            let probe_boxes = sweep::par_map(probe, threads, 1024, |(_, g)| boxed(g, margin));
            for ((l, g), b) in probe.iter().zip(probe_boxes) {
                let Some(bbox) = b else { continue };
                let (_, side, _) = spaces
                    .entry(space(&g.crs))
                    .or_insert_with(|| (g.crs.clone(), Default::default(), Default::default()));
                side.0.push((l, g));
                side.1.push(bbox);
            }
            // A geometry of the other side in another space than the probes' is swept with
            // its box as the probes' space sees it, if the test can hold between them (#525).
            let across = |from: &Crs, (lo, hi): sweep::Bbox, to: &Crs| {
                let envelope = plan.reach_in(from, [lo[0], lo[1], hi[0], hi[1]], to)?;
                Some((envelope.lower(), envelope.upper()))
            };
            for (l, g) in items {
                let (Some(bbox), Some(own)) =
                    (boxed(g, Margin::None), boxed(g, margin.other_side()))
                else {
                    continue;
                };
                for (crs, _, side) in spaces.values_mut() {
                    let bbox = if same_space(&g.crs, crs) {
                        Some(own)
                    } else {
                        across(&g.crs, bbox, crs)
                    };
                    if let Some(bbox) = bbox {
                        side.0.push((l, g));
                        side.1.push(bbox);
                    }
                }
            }
        }
        None => {
            // Every indexed geometry: swept in the index's trees, by the boxes it keeps
            // (#669). A probe goes into the lon/lat frame, its box taken there once (an
            // indexed one without a margin by its box in the frame), and into the tree of
            // each CRS without frame boxes that the test reaches.
            let own: Vec<&str> = index.own_trees().collect();
            let frame_spaces = index.frame_spaces();
            let placed = sweep::par_map(
                &(0..probe.len()).collect::<Vec<usize>>(),
                threads,
                1024,
                |&i| {
                    let g = &probe[i].1;
                    let mut out: Vec<(Place<'_>, sweep::Bbox)> = Vec::new();
                    let Some(r) = g.geometry.bounding_rect() else {
                        return out;
                    };
                    let bbox = [r.min().x, r.min().y, r.max().x, r.max().y];
                    if plan.frame_per_crs() {
                        // A distance across CRSs: each CRS of the frame with its own box.
                        for (t, target) in frame_spaces.iter().enumerate() {
                            if let Some(b) = plan.in_frame(&g.crs, bbox, Some(target)) {
                                out.push((Place::FrameOf(t), corners(b)));
                            }
                        }
                    } else {
                        // An indexed probe with no margin by its box in the frame, with no
                        // transform.
                        let entry = probe_entries
                            .map(|es| es[i])
                            .filter(|e| index.in_frame(e) && matches!(margin, Margin::None));
                        let framed = match entry {
                            Some(e) => Some(e.bbox()),
                            None => plan.in_frame(&g.crs, bbox, None).map(corners),
                        };
                        out.extend(framed.map(|b| (Place::Frame, b)));
                    }
                    for iri in &own {
                        let to = Crs::Other((*iri).to_owned());
                        if let Some(b) = plan.reach_in(&g.crs, bbox, &to) {
                            out.push((Place::Own(iri), corners(b)));
                        }
                    }
                    out
                },
            );
            // Without a test across CRSs, the frame's geometries of the probes' CRSs alone.
            let mut probe_crss: Vec<Crs> = Vec::new();
            for ((l, g), places) in probe.iter().zip(placed) {
                if !probe_crss.iter().any(|c| same_space(c, &g.crs)) {
                    probe_crss.push(g.crs.clone());
                }
                for (place, bbox) in places {
                    let (_, side, _) = placed_spaces
                        .entry(place)
                        .or_insert_with(|| (Crs::Crs84, Default::default(), Default::default()));
                    side.0.push((l, g));
                    side.1.push(bbox);
                }
            }
            for (place, (_, _, side)) in placed_spaces.iter_mut() {
                let entries: Box<dyn Iterator<Item = &crate::index::Entry>> = match place {
                    Place::Own(iri) => Box::new(index.own_entries(iri)),
                    Place::FrameOf(t) => index.frame_entries(Some(&frame_spaces[*t])),
                    Place::Frame if plan.crosses_crs() => index.frame_entries(None),
                    Place::Frame => Box::new(
                        probe_crss
                            .iter()
                            .flat_map(|crs| index.frame_entries(Some(crs))),
                    ),
                };
                for e in entries {
                    let Some(key) = K::of_entry(index, e) else {
                        continue;
                    };
                    side.0.push((key, index.geom(e)));
                    let (lo, hi) = e.bbox();
                    side.1.push(match place {
                        Place::Own(_) => (lo, hi),
                        _ => corners(
                            margin
                                .other_side()
                                .around(&Crs::Crs84, [lo[0], lo[1], hi[0], hi[1]]),
                        ),
                    });
                }
            }
        }
    }
    let mut out = Vec::new();
    for (_, (pl, pb), (ol, ob)) in spaces.into_values().chain(placed_spaces.into_values()) {
        let found = sweep::join(&pb, &ob, threads, limit - out.len(), &|i, j| {
            accepts(pl[i].1, ol[j].1)
        })?;
        out.extend(found.into_iter().map(|(i, j)| (pl[i].0, ol[j].0)));
    }
    Some(out)
}

/// What the tests of pairs made for the query of `ctx` keep to.
fn limits_of(ctx: &dyn SpatialContext) -> Limits {
    Limits::new(ctx.cancel_check(), ctx.query_memory())
}

struct Rewriter<'a> {
    ctx: &'a dyn SpatialContext,
    limits: Limits,
    loaded: Option<Option<Arc<SpatialIndex>>>,
    stats: RewriteStats,
    /// Inside `GRAPH`, or the query has a dataset: side evaluation on the default graph would
    /// not see the same data, so only rewrites that do not evaluate anything apply.
    scoped: usize,
    /// The names of the `GRAPH`s around, outermost first.
    graphs: Vec<spargebra::term::NamedNodePattern>,
    /// The graphs a dataset (`FROM`, `USING`) merges into the default graph, if there is one.
    from: Option<Vec<spargebra::term::NamedNode>>,
    fresh: usize,
    estimator: Estimator<'a>,
    /// The rows of the join sides evaluated by [`Self::side_values`], by geometry variable:
    /// the side's variables and its rows grouped by geometry literal.
    side_rows: HashMap<Variable, SideRows>,
    /// How often each variable is written in the query (see [`mentions`]); empty when not
    /// known, and then every variable counts as used.
    mentions: HashMap<String, usize>,
    /// Inside an `EXISTS`: its pattern is evaluated once per outer row with that row's values
    /// bound, so relation triples become plain geometry lookups and a test there, without the
    /// index (whose candidates would be found once per row, for the whole store).
    exists: usize,
    /// The distance `BIND`s of the FILTER being rewritten, as `(variable, call)` with the
    /// call as the FILTER reads it (#1016): a join on term ids whose test compares one of
    /// these calls binds its variable to the distances it measured, and sets
    /// `distance_bound` to it, so that the `BIND` is dropped.
    distance_binds: Vec<(Variable, Expression)>,
    distance_bound: Option<Variable>,
    /// Whether the last join found a pair of two different geometries (#1763): the pairs of a
    /// geometry with itself, in a join of a class with itself, say nothing.
    met: bool,
    /// The bytes of the literals put in `VALUES` blocks of constant tests so far (#1551).
    injected: usize,
    /// How many joins made of an `OPTIONAL` or `EXISTS` the pattern being rewritten is in (see
    /// [`Rewriter::beside`]).
    beside: usize,
    /// Inside the right side of a `LATERAL`, which reads the values of each row of the left.
    lateral: usize,
    /// The variables that the lookups of a relation triple's geometries bind and nothing else
    /// reads (see [`Rewriter::geometry_of`]).
    unread: HashSet<Variable>,
}

/// The most of them: a pattern no join is found for is rewritten once more, at every level.
const MAX_BESIDE: usize = 3;

/// How often each variable name is written in `query`.
fn mentions(query: &impl std::fmt::Display) -> HashMap<String, usize> {
    let text = query.to_string();
    let mut out = HashMap::new();
    let mut chars = text.char_indices().peekable();
    let mut in_string = None;
    while let Some((i, c)) = chars.next() {
        match (in_string, c) {
            (Some(q), '\\') if q != '<' => {
                chars.next();
            }
            (Some(q), c) if c == q || (q == '<' && c == '>') => in_string = None,
            (Some(_), _) => {}
            // `<` opens an IRI, unless it is the comparison (`<` or `<=`, spaced by Display).
            (None, '<') if !matches!(chars.peek(), Some((_, ' ' | '='))) => in_string = Some(c),
            (None, '"' | '\'') => in_string = Some(c),
            (None, '?' | '$') => {
                let start = i + 1;
                let mut end = start;
                while let Some(&(j, d)) = chars.peek() {
                    if d.is_alphanumeric() || d == '_' {
                        end = j + d.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                if end > start {
                    *out.entry(text[start..end].to_owned()).or_insert(0) += 1;
                }
            }
            _ => {}
        }
    }
    out
}

/// The solutions of one join side, grouped by the side's geometry.
struct SideRows {
    pattern: GraphPattern,
    rows: usize,
    variables: Vec<Variable>,
    by_geometry: HashMap<Literal, Vec<Vec<Option<GroundTerm>>>, FastBuildHasher>,
    /// Its geometries are computed by a `BIND` (#1796): its rows are bound from the block
    /// however few pairs each is in, or the evaluator would compute them again.
    computed: bool,
}

/// The side of a join whose geometries a `BIND` computes, evaluated: it probes the index, which
/// does not hold them. Without `rows`, only its geometries could be read.
struct Computed {
    var: Variable,
    rows: Option<SideRows>,
}

/// Rows a materialized join block may have; past it the pairs block is used.
const MAX_MATERIALIZED_ROWS: usize = 4_000_000;
/// Estimated rows past which a join side is evaluated for its geometries only, not its rows.
const MAX_SIDE_ROWS: f64 = 100_000.0;
/// Estimated rows past which a side whose geometries a `BIND` computes is left to the
/// evaluator: the computed geometries are all held at once, a buffer some 10 kB each.
const MAX_COMPUTED_ROWS: f64 = 10_000.0;
/// How many pairs, on average, each row of a side must be in for the block to bind that
/// side's rows: below it, looking the side up from each pair's geometry is cheaper than the
/// evaluator encoding the side's values in every row of the block.
const MIN_REUSE: usize = 4;
/// A side with a sub-select this many times smaller than the other probes the index with its
/// few geometries: reading all of the other side for a join on term ids takes longer.
const FEW_RATIO: f64 = 50.0;
/// Estimated rows past which a side that looks its geometries up in several ways is not read as
/// a sub-select: its rows go through the evaluator, some microseconds each.
const MAX_LOOKED_UP: f64 = 1_000_000.0;
/// The part of the larger side's rows a smaller one meets in the index from which reading them
/// all is faster.
const LOOKED_UP_RATIO: f64 = 16.0;

impl<'a> Rewriter<'a> {
    /// What was done, once the whole query is rewritten.
    fn finish(mut self) -> RewriteStats {
        if self.limits.over_memory() {
            self.stats.over_memory = self.stats.over_memory.or(self.ctx.query_memory());
        }
        self.stats
    }

    fn new(ctx: &'a dyn SpatialContext) -> Self {
        Self {
            ctx,
            limits: limits_of(ctx),
            loaded: None,
            stats: RewriteStats::default(),
            scoped: 0,
            graphs: Vec::new(),
            from: None,
            fresh: 0,
            estimator: Estimator::new(ctx),
            side_rows: HashMap::new(),
            mentions: HashMap::new(),
            exists: 0,
            distance_binds: Vec::new(),
            distance_bound: None,
            met: false,
            injected: 0,
            beside: 0,
            lateral: 0,
            unread: HashSet::new(),
        }
    }

    fn index(&mut self) -> Option<Arc<SpatialIndex>> {
        let ctx = self.ctx;
        Some(Arc::clone(
            self.loaded.get_or_insert_with(|| ctx.index()).as_ref()?,
        ))
    }

    fn fresh(&mut self) -> Variable {
        self.fresh += 1;
        Variable::new_unchecked(format!("_tripletrail_w{}", self.fresh))
    }

    /// Whether the context gives estimates: the cost model makes the choices.
    fn costed(&mut self) -> bool {
        let all_graphs = self.scoped > 0;
        let t = triple(
            TermPattern::Variable(Variable::new_unchecked("s")),
            AS_WKT,
            TermPattern::Variable(Variable::new_unchecked("o")),
        );
        self.estimator.triple(&t, all_graphs).is_some()
    }

    /// Estimated rows of a pattern, counting every graph inside `GRAPH` or a dataset.
    fn rows(&mut self, p: &GraphPattern) -> Option<f64> {
        let all_graphs = self.scoped > 0;
        self.estimator.rows(p, all_graphs)
    }

    /// The rows of the operands binding a variable: for triples alone, as the store follows
    /// the joins through their fanouts, where it can (#209); otherwise [`Self::rows`].
    fn bound_rows(&mut self, p: &GraphPattern) -> Option<f64> {
        let mut parts = Vec::new();
        cost::join_parts(p, &mut parts);
        let triples: Option<Vec<TriplePattern>> = parts
            .into_iter()
            .map(|part| match part {
                GraphPattern::Bgp { mut patterns } if patterns.len() == 1 => patterns.pop(),
                _ => None,
            })
            .collect();
        if let Some(triples) = triples
            && let Some(rows) = self.ctx.estimate_join(&triples, self.scoped > 0)
        {
            return Some(rows);
        }
        self.rows(p)
    }

    /// Whether a constant test of `var` is worth a `VALUES` block: the index would return
    /// few candidates next to the rows the operands binding `var` produce (otherwise the
    /// block costs more than the FILTER it saves). Always, without estimates.
    fn worth_injecting(
        &mut self,
        plan: &Plan,
        var: &Variable,
        constant: &Term,
        inner: &GraphPattern,
    ) -> bool {
        let Some(rows) = component(inner, var).0.and_then(|p| self.bound_rows(&p)) else {
            return true;
        };
        let Some(geom) = parse_wkt_literal(constant) else {
            return true;
        };
        let Some(index) = self.index() else {
            return true;
        };
        let Some(boxes) = reach(&index, plan, &geom) else {
            return true;
        };
        let start = Instant::now();
        let candidates = boxes
            .iter()
            .map(|search| index.estimate_candidates(search))
            .sum();
        self.stats.lookup += start.elapsed();
        let inject =
            candidates <= cost::ALWAYS_INJECT || candidates as f64 <= cost::INJECT_RATIO * rows;
        self.stats.skipped += usize::from(!inject);
        self.stats.decisions.push(Decision::Constant {
            var: var.clone(),
            candidates,
            rows,
            inject,
        });
        inject
    }

    /// The indexed geometries passing a constant test.
    fn constant_candidates(
        &mut self,
        plan: &Plan,
        constant: &Term,
    ) -> Option<(Arc<SpatialIndex>, Vec<u32>)> {
        let geom = parse_wkt_literal(constant)?;
        let index = self.index()?;
        let boxes = reach(&index, plan, &geom)?;
        let start = Instant::now();
        let ctx = self.ctx;
        // The test as the FILTER has it (its function, argument order and extras), the
        // constant and whether other CRSs are refused: the same key, the same geometries.
        let key = format!("{}\n{}\n{}", plan.conjunct, constant, strict_crs());
        let found = index.tested(key, || {
            let candidates: Vec<_> = boxes
                .iter()
                .flat_map(|search| index.candidates(search))
                .collect();
            let threads = tripletrail_store::par::query_threads();
            let found: Vec<_> = sweep::par_map(&candidates, threads, 256, |e| {
                (!ctx.cancelled() && plan.accepts_one(index.geom(e))).then_some(*e)
            })
            .into_iter()
            .flatten()
            .collect();
            (!ctx.cancelled()).then_some(found)
        });
        self.stats.lookup += start.elapsed();
        let found = found?;
        self.stats.filters += 1;
        self.stats.candidates += found.len();
        Some((index, found.to_vec()))
    }

    /// The candidates `slots` of a constant test of `var` as a table of their literals' term
    /// ids (#1556), when the index has them, the context makes tables, and the ids, with the
    /// literals' text already held, stay within the query memory.
    fn id_block(
        &mut self,
        index: &SpatialIndex,
        slots: &[u32],
        var: &Variable,
        budget: Option<usize>,
    ) -> Option<GraphPattern> {
        let ids: Vec<TermId> = slots
            .iter()
            .map(|&slot| index.slot_id(slot))
            .collect::<Option<_>>()?;
        let bytes = ids.len() * size_of::<TermId>();
        if budget.is_some_and(|b| self.injected * VALUES_COPIES + bytes > b / 2) {
            return None;
        }
        let block = self
            .ctx
            .table(std::slice::from_ref(var), IdRows { width: 1, ids })?;
        self.stats.id_blocks += 1;
        Some(block)
    }

    /// The geometries a join side can take: from a constant test of the same FILTER, or by
    /// evaluating the side on its own (`side`, when it shares no variable with the other side).
    /// `Some(None)` when neither is possible; `None` when the evaluation fails.
    fn side_values(
        &mut self,
        var: &Variable,
        side: Option<&GraphPattern>,
        known: &HashMap<Variable, LiteralSet>,
    ) -> Option<Option<LiteralSet>> {
        if let Some(k) = known.get(var) {
            return Some(Some(k.clone()));
        }
        if self.scoped > 0 {
            return Some(None);
        }
        let Some(p) = side else {
            return Some(None);
        };
        self.stats.sides_evaluated += 1;
        let small = self.rows(p).is_some_and(|r| r <= MAX_SIDE_ROWS);
        if let Some(rows) = small.then(|| self.side_rows_of(p, var)).flatten() {
            let set = rows.by_geometry.keys().cloned().collect();
            self.side_rows.insert(var.clone(), rows);
            return Some(Some(set));
        }
        let values = self.ctx.values_of(p, var)?;
        Some(Some(
            values
                .into_iter()
                .filter_map(|t| match t {
                    Term::Literal(l) => Some(l),
                    _ => None,
                })
                .collect(),
        ))
    }

    /// The rows of a join side, if the context gives them and every value fits in `VALUES`
    /// (no blank nodes, `var` bound to a literal).
    fn side_rows_of(&self, pattern: &GraphPattern, var: &Variable) -> Option<SideRows> {
        let mut variables: Vec<Variable> = in_scope(pattern).into_iter().collect();
        variables.sort_by(|x, y| x.as_str().cmp(y.as_str()));
        let at = variables.iter().position(|v| v == var)?;
        let rows = self.ctx.rows_of(pattern, &variables)?;
        if rows.len() > MAX_MATERIALIZED_ROWS {
            return None;
        }
        let mut by_geometry: HashMap<Literal, Vec<Vec<Option<GroundTerm>>>, FastBuildHasher> =
            HashMap::default();
        for row in rows {
            let Some(Term::Literal(geometry)) = row.get(at).cloned().flatten() else {
                return None;
            };
            let row = row
                .into_iter()
                .map(|t| match t {
                    None => Some(None),
                    Some(Term::NamedNode(n)) => Some(Some(GroundTerm::NamedNode(n))),
                    Some(Term::Literal(l)) => Some(Some(GroundTerm::Literal(l))),
                    Some(_) => None,
                })
                .collect::<Option<Vec<_>>>()?;
            by_geometry.entry(geometry).or_default().push(row);
        }
        Some(SideRows {
            pattern: pattern.clone(),
            rows: by_geometry.values().map(Vec::len).sum(),
            variables,
            by_geometry,
            computed: false,
        })
    }

    /// The join of `plan` when a `BIND` of a geometry function binds one of its sides, such as
    /// `BIND(geof:buffer(?a, 500, uom:metre) AS ?b) FILTER(geof:sfWithin(?w, ?b))` (#1796):
    /// that side is evaluated once and its geometries probe the index, where the evaluator
    /// tests every pair. Also gives the group with the `BIND` on its side of the join, which
    /// the block and the sides it binds are parts of. `None` leaves the test to the FILTER.
    #[allow(clippy::type_complexity)]
    fn join_computed(
        &mut self,
        plan: &Plan,
        (computed, other, stored): (&Variable, &Variable, bool),
        inner: &GraphPattern,
        known: &HashMap<Variable, LiteralSet>,
        left: &[(&Plan, Variable)],
        conjuncts: &[Expression],
    ) -> Option<(GraphPattern, Vec<GraphPattern>, GraphPattern)> {
        // The index holds no computed geometry, so it can't give the empty ones that match.
        if self.scoped > 0 || plan.joins_empties() {
            return None;
        }
        if !is_computed(inner, computed) {
            let given = stored && self.lateral == 0 && is_given(inner, computed);
            return given.then(|| {
                self.join_given(plan, (computed, other), inner, known, left, conjuncts)
            })?;
        }
        if !stored && !is_computed(inner, other) {
            return None;
        }
        let group = binds_on_their_side(inner.clone());
        let pattern = side(&group, computed, other)?;
        let few = self
            .rows(&pattern)
            .is_some_and(|rows| rows <= MAX_COMPUTED_ROWS);
        // Read by something else, a geometry is computed again for each row of the join: many
        // times, where few of them meet many.
        let read = self.read_elsewhere(computed)
            || self
                .computed_last(&pattern, computed)
                .is_some_and(|(_, also_read)| !also_read.is_empty());
        if (!few || !read || !stored)
            && let Some(found) = self.join_computed_ids(
                plan,
                (computed, other),
                (&group, &pattern, stored),
                left,
                conjuncts,
            )
        {
            let (mut block, sides) = found?;
            for v in [computed, other] {
                let Some((GraphPattern::Extend { expression, .. }, mut binds)) =
                    sides.iter().find_map(|s| self.computed_last(s, v))
                else {
                    continue;
                };
                if self.read_elsewhere(v) {
                    binds.push((v.clone(), expression));
                }
                for (variable, expression) in binds {
                    block = GraphPattern::Extend {
                        inner: Box::new(block),
                        variable,
                        expression,
                    };
                }
            }
            return Some((block, sides, group));
        }
        if !few || !stored || !is_repeatable(&pattern) {
            return None;
        }
        self.stats.sides_evaluated += 1;
        // Every row must have its geometry: one whose BIND failed leaves the variable unbound,
        // and would join with every pair of the block. Rows with blank nodes, which `VALUES`
        // can't hold, are left out of the block, which then binds the geometries alone.
        let (set, rows) = match self.side_rows_of(&pattern, computed) {
            Some(rows) => (rows.by_geometry.keys().cloned().collect(), Some(rows)),
            None => {
                let mut set = LiteralSet::default();
                for mut row in self.ctx.rows_of(&pattern, std::slice::from_ref(computed))? {
                    let Some(Term::Literal(l)) = row.pop().flatten() else {
                        return None;
                    };
                    set.insert(l);
                }
                (set, None)
            }
        };
        if set
            .iter()
            .any(|l: &Literal| l.datatype().as_str().strip_prefix(GEO) != Some("wktLiteral"))
        {
            return None;
        }
        let mut given = known.clone();
        given.insert(computed.clone(), set);
        let side = Computed {
            var: computed.clone(),
            rows: rows.map(|r| SideRows {
                computed: true,
                ..r
            }),
        };
        let (block, sides) = self.join_values(
            plan,
            (computed, other),
            &group,
            &given,
            left,
            conjuncts,
            Some(side),
        )?;
        Some((block, sides, group))
    }

    /// The join of `plan` when a sub-select or a service gives one of its geometries (#2438):
    /// that side is evaluated once, here, and probes the index with them; the block binds its
    /// rows. `None` when it has more than [`MAX_COMPUTED_ROWS`], or rows a block can't hold.
    #[allow(clippy::type_complexity)]
    fn join_given(
        &mut self,
        plan: &Plan,
        (given, other): (&Variable, &Variable),
        inner: &GraphPattern,
        known: &HashMap<Variable, LiteralSet>,
        left: &[(&Plan, Variable)],
        conjuncts: &[Expression],
    ) -> Option<(GraphPattern, Vec<GraphPattern>, GraphPattern)> {
        let pattern = side(inner, given, other)?;
        self.stats.sides_evaluated += 1;
        let most = GraphPattern::Slice {
            inner: Box::new(pattern.clone()),
            start: 0,
            length: Some(MAX_COMPUTED_ROWS as usize + 1),
        };
        let rows = self.side_rows_of(&most, given)?;
        let wkt = |l: &Literal| l.datatype().as_str().strip_prefix(GEO) == Some("wktLiteral");
        if rows.rows > MAX_COMPUTED_ROWS as usize || !rows.by_geometry.keys().all(wkt) {
            return None;
        }
        let mut sets = known.clone();
        sets.insert(given.clone(), rows.by_geometry.keys().cloned().collect());
        let side = Computed {
            var: given.clone(),
            rows: Some(SideRows {
                pattern: pattern.clone(),
                computed: true,
                ..rows
            }),
        };
        let vars = (given, other);
        let (block, sides) =
            self.join_values(plan, vars, inner, &sets, left, conjuncts, Some(side))?;
        // Evaluated again, it may give other rows (a `LIMIT`): only in the block's place.
        sides
            .contains(&pattern)
            .then(|| (block, sides, inner.clone()))
    }

    /// [`bound_last`], with the `BIND`s of geometry functions that its call reads written in the
    /// call: `BIND(st:ST_Transform(?g, 31370) AS ?t) BIND(st:ST_Buffer(?t, 50) AS ?b)`. Those that
    /// something else reads too come with it, each on what the side itself binds.
    fn computed_last(
        &self,
        p: &GraphPattern,
        var: &Variable,
    ) -> Option<(GraphPattern, Vec<(Variable, Expression)>)> {
        let GraphPattern::Extend {
            mut inner,
            variable,
            mut expression,
        } = bound_last(p, var)?
        else {
            return None;
        };
        let mut also_read: Vec<(Variable, Expression)> = Vec::new();
        loop {
            let mut read = HashSet::new();
            expression_variables(&expression, &mut read);
            let Some((v, below, call)) = read.into_iter().find_map(|v| {
                if !is_computed(&inner, &v) {
                    return None;
                }
                match bound_last(&inner, &v)? {
                    GraphPattern::Extend {
                        inner, expression, ..
                    } => Some((v, inner, expression)),
                    _ => None,
                }
            }) else {
                break;
            };
            let calls = Fixed {
                constants: HashMap::from([(v.clone(), call.clone())]),
                ..Fixed::default()
            };
            (inner, expression) = (below, calls.substitute(&expression));
            for (_, e) in &mut also_read {
                *e = calls.substitute(e);
            }
            if self.read_elsewhere(&v) {
                also_read.push((v, call));
            }
        }
        let last = GraphPattern::Extend {
            inner,
            variable,
            expression,
        };
        Some((last, also_read))
    }

    /// Whether more than its `BIND` and one place that reads it mention `v`.
    fn read_elsewhere(&self, v: &Variable) -> bool {
        self.mentions.get(v.as_str()) != Some(&2)
    }

    /// The join on term ids of a side of `group` whose geometry a `BIND` computes with the other
    /// one, `stored` or computed as well (#2438): the block, and the parts of the group it
    /// binds. `None` where the context does not offer it, `Some(None)` as [`Self::join_on_ids`].
    #[allow(clippy::type_complexity)]
    fn join_computed_ids(
        &mut self,
        plan: &Plan,
        (computed, other): (&Variable, &Variable),
        (group, side_of_computed, stored): (&GraphPattern, &GraphPattern, bool),
        left: &[(&Plan, Variable)],
        conjuncts: &[Expression],
    ) -> Option<Option<(GraphPattern, Vec<GraphPattern>)>> {
        let side_of_other = side(group, other, computed)?;
        let (first, _) = self.computed_last(side_of_computed, computed)?;
        let second = if stored {
            side_of_other.clone()
        } else {
            self.computed_last(&side_of_other, other)?.0
        };
        let found = self.join_on_ids(
            plan,
            (computed, other),
            (&first, &second),
            left,
            conjuncts,
            Instant::now(),
        )?;
        Some(found.map(|(block, _)| (block, vec![side_of_computed.clone(), side_of_other])))
    }

    /// One `VALUES` block for the pairs that binds, for each side whose rows are each in
    /// several pairs, every variable of that side from its rows: those sides need not be
    /// looked up again for each pair, and their triples are dropped (returned). A side whose
    /// rows are mostly in one pair each keeps its triples, looked up from its geometry.
    /// `None` if no side qualifies (or the block would be too large, for `budget` say).
    fn materialized(
        &mut self,
        (probe_var, other_var): (&Variable, &Variable),
        pairs: &[(&Literal, &Literal)],
        budget: Option<usize>,
    ) -> Option<(GraphPattern, Vec<GraphPattern>)> {
        let reused = |var: &Variable| {
            self.side_rows
                .get(var)
                .filter(|r| r.computed || r.rows.saturating_mul(MIN_REUSE) <= pairs.len())
        };
        let sides = [reused(probe_var), reused(other_var)];
        if sides.iter().all(Option::is_none) {
            return None;
        }
        // A geometry written only in its side's triple and in the test answered here is not
        // needed further once the triple is dropped: leaving it out saves copying (and the
        // evaluator encoding) a long literal per row.
        let needed = |v: &Variable| {
            !((v == probe_var || v == other_var) && self.mentions.get(v.as_str()) == Some(&2))
        };
        let keep: Vec<Vec<bool>> = sides
            .iter()
            .map(|s| s.map_or_else(Vec::new, |r| r.variables.iter().map(needed).collect()))
            .collect();
        let pick = |row: &[Option<GroundTerm>], keep: &[bool]| {
            row.iter()
                .zip(keep)
                .filter(|(_, k)| **k)
                .map(|(t, _)| t.clone())
                .collect::<Vec<_>>()
        };
        let rows_of = |i: usize, l: &Literal| -> Vec<Vec<Option<GroundTerm>>> {
            match sides[i] {
                Some(r) => r.by_geometry.get(l).map_or_else(Vec::new, |rows| {
                    rows.iter().map(|x| pick(x, &keep[i])).collect()
                }),
                None => vec![vec![Some(GroundTerm::Literal(l.clone()))]],
            }
        };
        let paired = PairedRows::new(pairs, rows_of);
        if paired.count() > MAX_MATERIALIZED_ROWS {
            return None;
        }
        let mut variables = [Vec::new(), Vec::new()];
        let mut consumed = Vec::new();
        for (i, var) in [probe_var, other_var].into_iter().enumerate() {
            match sides[i] {
                Some(r) => {
                    variables[i].extend(
                        r.variables
                            .iter()
                            .zip(&keep[i])
                            .filter(|(_, k)| **k)
                            .map(|(v, _)| v.clone()),
                    );
                    consumed.push(r.pattern.clone());
                }
                None => variables[i].push(var.clone()),
            }
        }
        let block = pairs_block(variables, &paired, budget)?;
        self.stats.materialized += 1;
        Some((block, consumed))
    }

    /// `VALUES (?a ?b) { ... }` with the pairs of geometries passing a two-variable test.
    /// `left` are the constant tests of the same FILTER left to it by the cost model.
    /// [`Self::join_values`] on term ids, when the context evaluates both sides so: the
    /// sides' rows are joined through the pairs of their geometries that pass the test, and
    /// the result goes to the evaluation as a table, in place of both sides. `None` if the
    /// context does not offer it (or the result is too large to hold); `Some(None)` once
    /// the query is cancelled.
    #[allow(clippy::type_complexity, clippy::too_many_arguments)]
    fn join_on_ids(
        &mut self,
        plan: &Plan,
        (a, b): (&Variable, &Variable),
        (pa, pb): (&GraphPattern, &GraphPattern),
        left: &[(&Plan, Variable)],
        conjuncts: &[Expression],
        start: Instant,
    ) -> Option<Option<(GraphPattern, Vec<GraphPattern>)>> {
        // Without the sweep-line join, joins probe the index (see `SpatialContext::sweep_join`).
        if self.scoped > 0 || !self.ctx.sweep_join() {
            return None;
        }
        // A side the context stopped reading because the query was cancelled (its timeout)
        // ends the rewrite here: the other ways of joining would evaluate the sides again,
        // which on large sides runs far past the timeout (#338).
        // A slow join logs which side it was reading when it was cut off, and when the first
        // side was read, so that a timeout says where its time went (#340).
        // Each side with the FILTER's tests of its own variables alone (a CRS prefix of its
        // literals, say), which the context may apply as it reads the side (#784): the pairs
        // of literals they leave out are then neither swept nor tested.
        let join = &plan.conjunct;
        let (qa, qb) = (narrowed(pa, conjuncts, join), narrowed(pb, conjuncts, join));
        // Within the query memory (#811): the side estimated smaller is held, read in parts
        // of a quarter of it, and the other is swept against it one part at a time, each
        // part's pairs added to the table; the sides' rows, boxes and the table all count.
        let budget = self.ctx.query_memory();
        let part = budget.map_or(usize::MAX, |b| (b / 4).max(1));
        let hold_a = match (self.rows(pa), self.rows(pb)) {
            (Some(x), Some(y)) => x <= y,
            _ => true,
        };
        let (held_var, held_q, streamed_var, streamed_q) = if hold_a {
            (a, &qa, b, &qb)
        } else {
            (b, &qb, a, &qa)
        };
        let mut held: Vec<IdSide> = Vec::new();
        let mut held_bytes = 0usize;
        let mut over = false;
        let unread = self.unread.clone();
        let read = side_each(self.ctx, &unread, (held_q, held_var), part, &mut |side| {
            held_bytes += side_bytes(&side);
            held.push(side);
            over = budget.is_some_and(|b| held_bytes > b / 2);
            !over
        });
        if over {
            return self.over_memory(budget, start);
        }
        if read.is_none() {
            note_slow(start, || side_not_read(held_var, self.ctx.cancelled()));
            return self.ctx.cancelled().then_some(None);
        }
        let held_rows: usize = held.iter().map(|s| s.rows.len()).sum();
        let held_geometries: usize = held.iter().map(|s| s.geometries.len()).sum();
        note_slow(start, || {
            format!("side read: {held_var} {held_rows} rows ({held_geometries} geometries)")
        });
        self.stats.sides_evaluated += 2;
        let mut ids: Vec<TermId> = Vec::new();
        let mut variables: Option<Vec<Variable>> = None;
        // A distance BIND of this FILTER computing the call the plan compares, if the
        // context takes a column of distances: the join hands it the ones it measured.
        let bound = plan
            .distance_call()
            .filter(|_| self.ctx.takes_terms())
            .and_then(|call| {
                self.distance_binds
                    .iter()
                    .find(|(_, c)| c == call)
                    .map(|(v, _)| v.clone())
            });
        let mut distances: Option<Vec<Term>> = bound.as_ref().map(|_| Vec::new());
        let (mut streamed_rows, mut pairs, mut total) = (0usize, 0usize, 0usize);
        // `Some(None)`: cancelled; `None`: given up (the table too large, say).
        let mut outcome: Option<Option<()>> = Some(Some(()));
        let side = (streamed_q, streamed_var);
        let streamed = side_each(self.ctx, &unread, side, part, &mut |part| {
            streamed_rows += part.rows.len();
            for h in &held {
                let (side_a, side_b) = if hold_a { (h, &part) } else { (&part, h) };
                if variables.is_none() {
                    let mut v = side_a.variables.clone();
                    v.extend(side_b.variables.iter().cloned());
                    variables = Some(v);
                }
                // The rows the budget still has room for: the join stops at the first ones
                // past it, rather than once it holds them all (#1688).
                let per_row = (side_a.rows.width + side_b.rows.width) * size_of::<TermId>()
                    + distances.as_ref().map_or(0, |_| DISTANCE_BYTES);
                let taken = held_bytes + side_bytes(&part) + total * per_row;
                let room = budget.map_or(usize::MAX, |b| b.saturating_sub(taken) / per_row.max(1));
                match self.pairs_on_ids(
                    plan,
                    (a, b),
                    (side_a, side_b),
                    left,
                    start,
                    (&mut ids, room),
                    distances.as_mut(),
                ) {
                    Pairs::Found { pairs: p, rows } => {
                        pairs += p;
                        total += rows;
                    }
                    Pairs::PastRoom => {
                        over = true;
                        return false;
                    }
                    Pairs::Cancelled => {
                        outcome = Some(None);
                        return false;
                    }
                    Pairs::TooMany => {
                        // So many as a block of values would pass the budget as well.
                        let pairs = MAX_TABLE_IDS * size_of::<TermId>() / per_row.max(1);
                        over = budget.is_some_and(|b| pairs > most_values(b));
                        outcome = None;
                        return false;
                    }
                }
            }
            true
        });
        if over {
            return self.over_memory(budget, start);
        }
        match outcome {
            None => {
                self.stats.lookup += start.elapsed();
                return None;
            }
            Some(None) => {
                self.stats.lookup += start.elapsed();
                return Some(None);
            }
            Some(Some(())) => {}
        }
        if streamed.is_none() {
            note_slow(start, || side_not_read(streamed_var, self.ctx.cancelled()));
            return self.ctx.cancelled().then_some(None);
        }
        let (rows_a, rows_b) = if hold_a {
            (held_rows, streamed_rows)
        } else {
            (streamed_rows, held_rows)
        };
        let probe_var = if hold_a { a } else { b };
        let mut variables = variables.unwrap_or_default();
        // A computed geometry has no id outside its side (#2438).
        for (var, side) in [(a, pa), (b, pb)] {
            if matches!(side, GraphPattern::Extend { variable, .. } if variable == var)
                && let Some(at) = variables.iter().position(|v| v == var)
            {
                let (mut n, width) = (0, variables.len());
                ids.retain(|_| {
                    n += 1;
                    (n - 1) % width != at
                });
                variables.remove(at);
            }
        }
        let width = variables.len();
        self.stats.joins += 1;
        let table = match (bound, distances) {
            (Some(var), Some(distances)) => {
                variables.push(var.clone());
                let table = self
                    .ctx
                    .table_with_terms(&variables, IdRows { width, ids }, distances);
                if table.is_some() {
                    self.distance_bound = Some(var);
                }
                table
            }
            _ => self.ctx.table(&variables, IdRows { width, ids }),
        };
        note_slow(start, || format!("a table of {total} rows"));
        self.stats.lookup += start.elapsed();
        let table = table?;
        if self.costed() {
            self.stats.decisions.push(Decision::IdJoin {
                a: a.clone(),
                b: b.clone(),
                rows_a,
                rows_b,
                probe: probe_var.clone(),
                pairs,
                rows: total,
            });
        }
        self.stats.materialized += 1;
        Some(Some((table, vec![pa.clone(), pb.clone()])))
    }

    /// [`Self::join_on_ids`] of sides that hold more than triples, or `None` past the query
    /// memory: the index takes less.
    #[allow(clippy::type_complexity)]
    fn join_looked_up(
        &mut self,
        plan: &Plan,
        vars: (&Variable, &Variable),
        (pa, pb): (&GraphPattern, &GraphPattern),
        left: &[(&Plan, Variable)],
        conjuncts: &[Expression],
        start: Instant,
    ) -> Option<Option<(GraphPattern, Vec<GraphPattern>)>> {
        let found = self.join_on_ids(plan, vars, (pa, pb), left, conjuncts, start)?;
        if self.stats.over_memory.take().is_some() {
            return None;
        }
        Some(found)
    }

    /// Whether one side has a sub-select (`LIMIT 10`, say) and is far smaller than the other
    /// ([`FEW_RATIO`]).
    fn few_from_sub_select(&mut self, a: &GraphPattern, b: &GraphPattern) -> bool {
        let few = match (self.rows(a), self.rows(b)) {
            (Some(x), Some(y)) if x * FEW_RATIO <= y => a,
            (Some(x), Some(y)) if y * FEW_RATIO <= x => b,
            _ => return false,
        };
        has_sub_select(few)
    }

    /// Ends a join on ids past the query memory `budget` (#811): the query fails with the
    /// memory error.
    fn over_memory(
        &mut self,
        budget: Option<usize>,
        start: Instant,
    ) -> Option<Option<(GraphPattern, Vec<GraphPattern>)>> {
        note_slow(start, || "past the query memory".to_owned());
        self.stats.lookup += start.elapsed();
        self.stats.over_memory = budget;
        Some(None)
    }

    /// The pairs of two sides (or parts of sides) on term ids passing `plan`, a row per pair
    /// of their rows appended to `ids` (`side_a`'s columns, then `side_b`'s), at most `room`
    /// rows.
    #[allow(clippy::too_many_arguments)]
    fn pairs_on_ids(
        &mut self,
        plan: &Plan,
        (a, b): (&Variable, &Variable),
        (side_a, side_b): (&IdSide, &IdSide),
        left: &[(&Plan, Variable)],
        start: Instant,
        (ids, room): (&mut Vec<TermId>, usize),
        mut distances: Option<&mut Vec<Term>>,
    ) -> Pairs {
        // Rows and geometries are numbered in 32 bits below.
        if [&side_a, &side_b]
            .iter()
            .any(|s| s.rows.len() >= u32::MAX as usize || s.geometries.len() >= u32::MAX as usize)
        {
            return Pairs::TooMany;
        }
        debug_assert!(
            [&side_a, &side_b]
                .iter()
                .all(|s| s.geometries.is_sorted_by_key(|g| g.id))
        );
        let threads = tripletrail_store::par::query_threads();
        // The constant tests left to the FILTER hold in every row too.
        // Geometries are keyed by their place in the side's `geometries`.
        // Geometries are parsed only for a test: a constant one here, the join's below.
        fn keep<'s>(side: &'s IdSide, tests: &[&Plan], threads: usize) -> Vec<Lazy<'s>> {
            let items: Vec<Lazy<'s>> = side
                .geometries
                .iter()
                .enumerate()
                .map(|(i, geometry)| Lazy {
                    at: i as u32,
                    geometry,
                    parsed: std::sync::OnceLock::new(),
                })
                .collect();
            if tests.is_empty() {
                return items;
            }
            let passes = sweep::par_map(&items, threads, 256, |l| {
                l.geom(&*side.load)
                    .is_some_and(|g| tests.iter().all(|p| p.accepts_one(g)))
            });
            items
                .into_iter()
                .zip(passes)
                .filter_map(|(l, ok)| ok.then_some(l))
                .collect()
        }
        let tests = |var: &Variable| -> Vec<&Plan> {
            left.iter()
                .filter(|(_, v)| v == var)
                .map(|(p, _)| *p)
                .collect()
        };
        let (geoms_a, geoms_b) = (
            keep(side_a, &tests(a), threads),
            keep(side_b, &tests(b), threads),
        );
        note_slow(start, || {
            format!(
                "geometries kept after the constant tests: {a} {}, {b} {}",
                geoms_a.len(),
                geoms_b.len()
            )
        });
        // The smaller side probes, grown by the test's margin.
        let probe_a = geoms_a.len() <= geoms_b.len();
        let (probe, other) = if probe_a {
            (&geoms_a, &geoms_b)
        } else {
            (&geoms_b, &geoms_a)
        };
        let probe_var = if probe_a { a } else { b };
        let (load_probe, load_other, read_other) = if probe_a {
            (&*side_a.load, &*side_b.load, &*side_b.read)
        } else {
            (&*side_b.load, &*side_a.load, &*side_a.read)
        };
        let ctx = self.ctx;
        let accepts = |p: &Lazy<'_>, o: &Lazy<'_>| {
            if ctx.cancelled() {
                return false;
            }
            let (Some(probe_geom), Some(other_geom)) = (p.geom(load_probe), o.geom(load_other))
            else {
                return false;
            };
            plan.accepts(&|v: &Variable| {
                if v == probe_var {
                    probe_geom
                } else {
                    other_geom
                }
            })
        };
        let pairing = Instant::now();
        let test = |probe_geom: &Geom, other_geom: &Geom| {
            plan.passes(&|v: &Variable| {
                if v == probe_var {
                    probe_geom
                } else {
                    other_geom
                }
            })
        };
        let cancelled = || ctx.cancelled();
        // Every pair of geometries is at least a row.
        let (wa, wb) = (side_a.rows.width, side_b.rows.width);
        let width = wa + wb;
        let most = MAX_TABLE_IDS.saturating_sub(ids.len()) / width.max(1);
        let pair_room = PairRoom::new(room.min(most));
        let refine = Refine {
            load_probe,
            read_other,
            test: &test,
            cancelled: &cancelled,
            started: start,
            room: &pair_room,
        };
        let found = sweep_lazy(
            plan.margin,
            plan.crosses_crs(),
            probe,
            other,
            threads,
            &accepts,
            &refine,
            max_candidates(ctx.query_memory()),
        );
        self.stats.pairing += pairing.elapsed();
        // Past the room, or past what a table holds.
        let past = |rows: usize| {
            if rows > room {
                Pairs::PastRoom
            } else {
                Pairs::TooMany
            }
        };
        if ctx.cancelled() {
            return Pairs::Cancelled;
        }
        let Some(found) = found else {
            return past(pair_room.limit.saturating_add(1));
        };
        self.stats.sweeps += 1;
        self.stats.candidates += found.len();
        // The sides' own geometries tell which systems were not compared (#1763).
        self.met = true;
        let id_of = |side: &IdSide, at: u32| side.geometries[at as usize].id;
        let (probe_side, other_side) = if probe_a {
            (side_a, side_b)
        } else {
            (side_b, side_a)
        };
        if let Some(notes) = mixed_crs_notes().filter(|_| !plan.crosses_crs())
            && found
                .iter()
                .all(|&(p, o, _)| id_of(probe_side, p) == id_of(other_side, o))
            && let Some(first) = side_a.geometries.first()
            && let Some(far) = side_a
                .geometries
                .iter()
                .chain(&side_b.geometries)
                .find(|g| !same_space(&g.crs, &first.crs))
        {
            notes.note(&far.crs, &first.crs);
        }
        // The rows of each side by geometry, then a row per pair of rows.
        let (rows_a, rows_b) = (
            RowsByGeometry::new(side_a, threads),
            RowsByGeometry::new(side_b, threads),
        );
        let pair = |&(p, o, _): &Found| if probe_a { (p, o) } else { (o, p) };
        let mut total = 0usize;
        for f in &found {
            let (ga, gb) = pair(f);
            total += rows_a.of(ga).len() * rows_b.of(gb).len();
        }
        // The pairs of empty geometries, which have no box to sweep (#1712).
        let mut empties: Vec<(Vec<usize>, Vec<usize>)> = Vec::new();
        if plan.joins_empties() {
            let empties_b = empty_rows(side_b, &tests(b));
            if !empties_b.is_empty() {
                for (geom_a, ra) in empty_rows(side_a, &tests(a)) {
                    for (geom_b, rb) in &empties_b {
                        if plan.accepts(&|v: &Variable| if v == a { &geom_a } else { geom_b }) {
                            total += ra.len() * rb.len();
                            empties.push((ra.clone(), rb.clone()));
                        }
                    }
                }
            }
        }
        if total > room.min(most) {
            return past(total);
        }
        ids.reserve(total * width);
        if let Some(d) = distances.as_mut() {
            d.reserve(total);
        }
        for f in &found {
            let (ga, gb) = pair(f);
            let rb = rows_b.of(gb);
            // The distance as the BIND would give it: an `xsd:double` (see `double` in
            // tripletrail-geo's functions), the same for every row of the pair. Written out only
            // for a column of them: the text takes longer than the pair's rows (#1700).
            let distance = distances.is_some().then(|| Term::from(Literal::from(f.2)));
            for &x in rows_a.of(ga) {
                let x = x as usize;
                for &y in rb {
                    let y = y as usize;
                    ids.extend_from_slice(&side_a.rows.ids[x * wa..(x + 1) * wa]);
                    ids.extend_from_slice(&side_b.rows.ids[y * wb..(y + 1) * wb]);
                    if let (Some(d), Some(distance)) = (distances.as_mut(), &distance) {
                        d.push(distance.clone());
                    }
                }
            }
        }
        // No distances here: the distance of an empty geometry is an error.
        for (ra, rb) in &empties {
            for &x in ra {
                for &y in rb {
                    ids.extend_from_slice(&side_a.rows.ids[x * wa..(x + 1) * wa]);
                    ids.extend_from_slice(&side_b.rows.ids[y * wb..(y + 1) * wb]);
                }
            }
        }
        Pairs::Found {
            pairs: found.len() + empties.len(),
            rows: total,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn join_values(
        &mut self,
        plan: &Plan,
        (a, b): (&Variable, &Variable),
        inner: &GraphPattern,
        known: &HashMap<Variable, LiteralSet>,
        left: &[(&Plan, Variable)],
        conjuncts: &[Expression],
        computed: Option<Computed>,
    ) -> Option<(GraphPattern, Vec<GraphPattern>)> {
        let start = Instant::now();
        self.side_rows.clear();
        let computed = computed.map(|c| {
            if let Some(rows) = c.rows {
                self.side_rows.insert(c.var.clone(), rows);
            }
            c.var
        });
        let (side_a, side_b) = (side(inner, a, b), side(inner, b, a));
        // On term ids, the join reads the sides' boxes, not the index.
        let on_ids = match (&side_a, &side_b) {
            (Some(pa), Some(pb)) if !known.contains_key(a) && !known.contains_key(b) => {
                Some((pa, pb))
            }
            _ => None,
        };
        let mut tried_ids = false;
        if let Some((pa, pb)) = on_ids
            && !has_lookup(pa)
            && !has_lookup(pb)
            && !self.few_from_sub_select(pa, pb)
        {
            tried_ids = true;
            if let Some(found) = self.join_on_ids(plan, (a, b), (pa, pb), left, conjuncts, start) {
                return found;
            }
        }
        let index = self.index()?;
        // Sizes before evaluating anything: exact after a constant test, else estimated.
        let mut size = |var: &Variable, side: &Option<GraphPattern>| match known.get(var) {
            Some(k) => Some(k.len() as f64),
            None => self.rows(side.as_ref()?),
        };
        let (rows_a, rows_b) = (size(a, &side_a), size(b, &side_b));
        // Two sides that something else joins (`?a ex:nr ?n . ?b ex:nr ?n`) can't be evaluated
        // apart: their rows are tested as they are, unless they are far more than the geometries,
        // which would otherwise all be joined with each other (#2439).
        if side_a.is_none()
            && side_b.is_none()
            && rows_a.is_none()
            && rows_b.is_none()
            && computed.is_none()
            && component(inner, a)
                .0
                .and_then(|p| self.bound_rows(&p))
                .is_some_and(|rows| rows <= index.stats().geometries as f64 * cost::CLEAR_RATIO)
        {
            self.stats.lookup += start.elapsed();
            return None;
        }
        // Two sides in one `GRAPH ?g`: the geometries each takes over all graphs. The triples
        // stay, so that the join keeps the pairs of one graph.
        let in_graphs;
        let known = if side_a.is_none() && side_b.is_none() && self.scoped == 0 {
            let mut sets = known.clone();
            for (var, other) in [(a, b), (b, a)] {
                if !sets.contains_key(var)
                    && let Some(side) = side_in_graphs(inner, var, other)
                {
                    self.stats.sides_evaluated += 1;
                    let values = self.ctx.values_of(&side, var)?;
                    let literals = values.into_iter().filter_map(|t| match t {
                        Term::Literal(l) => Some(l),
                        _ => None,
                    });
                    sets.insert(var.clone(), literals.collect());
                }
            }
            in_graphs = sets;
            &in_graphs
        } else {
            known
        };
        // One side clearly smaller: probe from it, evaluated if need be, without evaluating
        // the other, whose candidates the final join checks anyway.
        let clear = match (rows_a, rows_b) {
            _ if computed.is_some() => Some(computed.as_ref() == Some(a)),
            (Some(x), Some(y)) if x * cost::CLEAR_RATIO <= y => Some(true),
            (Some(x), Some(y)) if y * cost::CLEAR_RATIO <= x => Some(false),
            _ => None,
        };
        // The sides of a relation triple look their geometries up in one of several ways, which
        // a join on term ids reads as a sub-select (#2439): instead of the index, unless a small
        // side meets few geometries there.
        let looked_up = on_ids.filter(|(pa, pb)| {
            computed.is_none()
                && (has_lookup(pa) || has_lookup(pb))
                && [rows_a, rows_b]
                    .iter()
                    .all(|r| r.is_some_and(|r| r <= MAX_LOOKED_UP))
        });
        if clear.is_none()
            && let Some(sides) = looked_up
            && let Some(found) = self.join_looked_up(plan, (a, b), sides, left, conjuncts, start)
        {
            return found;
        }
        let evaluated_before = self.stats.sides_evaluated;
        let mut by_estimate = false;
        let mut chosen = None;
        if let Some(probe_a) = clear {
            let (var, side) = if probe_a { (a, &side_a) } else { (b, &side_b) };
            if let Some(set) = self.side_values(var, side.as_ref(), known)? {
                by_estimate = true;
                // The other side is not needed to probe, but if it is much smaller than the
                // index, its geometries are worth knowing: candidates outside it (other
                // classes of features in the same place) are then skipped before their exact
                // test instead of after it, in the final join.
                let (other_var, other_side, other_rows) = if probe_a {
                    (b, &side_b, rows_b)
                } else {
                    (a, &side_a, rows_a)
                };
                let narrow = other_rows
                    .is_some_and(|r| r * cost::CLEAR_RATIO <= index.stats().geometries as f64);
                let other_set = match known.get(other_var) {
                    Some(k) => Some(k.clone()),
                    None if narrow => self.side_values(other_var, other_side.as_ref(), known)?,
                    None => None,
                };
                chosen = Some(if probe_a {
                    (Some(set), other_set)
                } else {
                    (other_set, Some(set))
                });
            }
        }
        let (sa, sb) = match chosen {
            Some(c) => c,
            // A side narrowed by a constant test is usually small: probe from it without
            // evaluating the other side, whose candidates the final join checks anyway.
            None => match (known.get(a), known.get(b)) {
                (Some(k), None) => (Some(k.clone()), None),
                (None, Some(k)) => (None, Some(k.clone())),
                _ => (
                    self.side_values(a, side_a.as_ref(), known)?,
                    self.side_values(b, side_b.as_ref(), known)?,
                ),
            },
        };
        let probe_a = match (&sa, &sb) {
            (Some(va), Some(vb)) => {
                // With a clear estimate the chosen side probes; else the smaller one.
                if by_estimate {
                    clear == Some(true)
                } else {
                    va.len() <= vb.len()
                }
            }
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => true,
        };
        let (probe_set, other) = if probe_a { (sa, sb) } else { (sb, sa) };
        let (probe_var, other_var) = if probe_a { (a, b) } else { (b, a) };
        let global = probe_set.is_none();
        let limit = if global { MAX_GLOBAL_PAIRS } else { usize::MAX };
        // The geometries, parsed once (the probe side, and the other side if it is known).
        // All indexed geometries on both sides: their entries too, for their boxes.
        let mut probe_entries: Option<Vec<&crate::index::Entry>> =
            probe_set.is_none().then(|| index.entries().collect());
        let mut probe: Vec<(Literal, Arc<Geom>)> = match &probe_entries {
            None => parsed(self.ctx, probe_set.iter().flat_map(|set| set.iter())),
            Some(entries) => entries
                .iter()
                .map(|e| (index.literal(e).clone(), Arc::clone(index.geom(e))))
                .collect(),
        };
        if clear.is_some()
            && let Some(sides) = looked_up
        {
            let larger = rows_a.unwrap_or(0.0).max(rows_b.unwrap_or(0.0));
            let few = (larger / LOOKED_UP_RATIO) as usize;
            let mut met = 0;
            let many = probe.iter().any(|(_, geom)| {
                for search in reach(&index, plan, geom).iter().flatten() {
                    met += index
                        .candidates(search)
                        .take(few + 1 - met.min(few))
                        .count();
                }
                met > few
            });
            if many
                && let Some(found) =
                    self.join_looked_up(plan, (a, b), sides, left, conjuncts, start)
            {
                return found;
            }
        }
        // The constant tests left to the FILTER hold in every row too: geometries failing them
        // need not be probed, nor matched.
        let passes = |var: &Variable, g: &Geom| {
            left.iter()
                .filter(|(_, v)| v == var)
                .all(|(p, _)| p.accepts_one(g))
        };
        let threads = tripletrail_store::par::query_threads();
        if left.iter().any(|(_, v)| v == probe_var) {
            let keep = sweep::par_map(&probe, threads, 256, |(_, g)| passes(probe_var, g));
            if let Some(entries) = probe_entries.as_mut() {
                let mut keep = keep.iter();
                entries.retain(|_| keep.next().copied().unwrap_or(false));
            }
            let mut keep = keep.into_iter();
            probe.retain(|_| keep.next().unwrap_or(false));
        }
        let mut other_items: Option<Vec<(Literal, Arc<Geom>)>> =
            other.as_ref().map(|o| parsed(self.ctx, o.iter()));
        if let Some(items) = other_items.as_mut()
            && left.iter().any(|(_, v)| v == other_var)
        {
            let keep = sweep::par_map(items, threads, 256, |(_, g)| passes(other_var, g));
            let mut keep = keep.into_iter();
            items.retain(|_| keep.next().unwrap_or(false));
        }
        let other_set: Option<LiteralSet> = other_items
            .as_ref()
            .map(|items| items.iter().map(|(l, _)| l.clone()).collect());
        // Without a set to check against, the candidates are tested as they come.
        let test_candidates = other.is_none() && left.iter().any(|(_, v)| v == other_var);
        // Both sides large: sweep them, else probe the index with each geometry of the
        // smaller one. Without a set, the other side is every indexed geometry.
        let other_len = other_items
            .as_ref()
            .map_or_else(|| index.stats().geometries, Vec::len);
        let costed = self.costed();
        let sweep = costed && self.ctx.sweep_join() && cost::sweep(probe.len(), other_len);
        if costed {
            self.stats.decisions.push(Decision::Join {
                a: a.clone(),
                b: b.clone(),
                rows_a,
                rows_b,
                probe: probe_var.clone(),
                by_estimate,
                evaluated: self.stats.sides_evaluated - evaluated_before,
                sweep,
            });
        }
        // The exact test of a candidate pair on the parsed geometries, after the constant
        // tests left to the FILTER if the candidate comes from the index unchecked.
        let ctx = self.ctx;
        let accepts = |probe_geom: &Geom, other_geom: &Geom| {
            // Once cancelled, every pair is rejected: the loops end fast and the block is
            // dropped below.
            if ctx.cancelled() {
                return false;
            }
            if test_candidates && !passes(other_var, other_geom) {
                return false;
            }
            plan.accepts(&|v: &Variable| {
                if v == probe_var {
                    probe_geom
                } else {
                    other_geom
                }
            })
        };
        // The empty geometries each side may take, when the test holds between them (#1712).
        let empties: Vec<(&Literal, Arc<Geom>)> = if plan.joins_empties() {
            index
                .unreadable()
                .iter()
                .filter_map(|l| Some((l, ctx.geometry(l)?)))
                .filter(|(_, g)| g.geometry.bounding_rect().is_none())
                .collect()
        } else {
            Vec::new()
        };
        let empties_of = |var: &Variable, set: Option<&LiteralSet>| -> Vec<(&Literal, &Geom)> {
            empties
                .iter()
                .filter(|(l, g)| set.is_none_or(|s| s.contains(*l)) && passes(var, g))
                .map(|(l, g)| (*l, &**g))
                .collect()
        };
        let pairing = Instant::now();
        // The pairs are found within the query memory too (#1688): `None` past it.
        let budget = self.ctx.query_memory();
        let most = budget.map_or(usize::MAX, most_values);
        let pairs: Option<Vec<(&Literal, &Literal)>> = if sweep {
            let limit = if global { MAX_SWEEP_PAIRS } else { usize::MAX };
            let found = sweep_pairs(
                &index,
                plan,
                &probe,
                probe_entries.as_deref(),
                other_items.as_deref(),
                limit.min(most),
                &accepts,
            );
            if found.is_none() && (limit <= most || ctx.cancelled()) {
                self.stats.lookup += start.elapsed();
                self.stats.pairing += pairing.elapsed();
                return None;
            }
            self.stats.sweeps += 1;
            found
        } else {
            // Index nested loop: the candidates of every probe geometry, then their exact
            // tests on every core, some at a time.
            let mut candidates: Vec<(usize, &crate::index::Entry)> = Vec::new();
            let (mut pairs, mut met) = (Vec::new(), 0usize);
            let mut test = |candidates: &mut Vec<(usize, &'_ crate::index::Entry)>| {
                let found = sweep::par_map(candidates, threads, 64, |&(i, e)| {
                    accepts(&probe[i].1, index.geom(e)).then_some((&probe[i].0, index.literal(e)))
                });
                candidates.clear();
                pairs.extend(found.into_iter().flatten());
                pairs.len() <= most
            };
            let mut fits = true;
            for (i, (_, geom)) in probe.iter().enumerate() {
                if i % 1024 == 0 && ctx.cancelled() {
                    break;
                }
                let Some(boxes) = reach(&index, plan, geom) else {
                    continue;
                };
                let found = boxes.iter().flat_map(|search| index.candidates(search));
                for e in found {
                    if other_set
                        .as_ref()
                        .is_some_and(|o| !o.contains(index.literal(e)))
                    {
                        continue;
                    }
                    candidates.push((i, e));
                    met += 1;
                    if met > limit {
                        self.stats.lookup += start.elapsed();
                        self.stats.pairing += pairing.elapsed();
                        return None;
                    }
                    if candidates.len() >= PROBED_AT_ONCE && !test(&mut candidates) {
                        fits = false;
                        break;
                    }
                }
                if !fits {
                    break;
                }
            }
            (fits && test(&mut candidates)).then_some(pairs)
        };
        let other_empties = empties_of(other_var, other.as_ref());
        let pairs = pairs.map(|mut pairs| {
            for (p, probe_geom) in empties_of(probe_var, probe_set.as_ref()) {
                for &(o, other_geom) in &other_empties {
                    if accepts(probe_geom, other_geom) {
                        pairs.push((p, o));
                    }
                }
            }
            pairs
        });
        self.stats.lookup += start.elapsed();
        self.stats.pairing += pairing.elapsed();
        if ctx.cancelled() {
            return None;
        }
        // The block of values is within the query memory as well (#1688): at least one term a
        // pair, then what it holds, both before it is made.
        let count = pairs.as_ref().map_or(0, Vec::len);
        let met = pairs.iter().flatten().any(|(p, o)| p != o);
        let found = pairs.filter(|pairs| pairs.len() <= most).and_then(|pairs| {
            let vars = (probe_var, other_var);
            self.materialized(vars, &pairs, budget)
                .or_else(|| Some((pairs_pattern(vars, &pairs, budget)?, Vec::new())))
        });
        self.side_rows.clear();
        let Some(found) = found else {
            // Joined on term ids after all, in far less memory, where that is possible.
            if let Some((pa, pb)) = on_ids
                && !tried_ids
                && looked_up.is_none()
                && let Some(found) =
                    self.join_on_ids(plan, (a, b), (pa, pb), left, conjuncts, start)
            {
                return found;
            }
            if computed.is_some() {
                // The evaluator can still answer it, a pair at a time.
                self.stats.lookup += start.elapsed();
                return None;
            }
            return self.over_memory(budget, start).flatten();
        };
        self.stats.joins += 1;
        self.stats.candidates += count;
        self.met = met;
        Some(found)
    }

    /// Puts a lone candidate block before the triples that bind its variables, joined to them
    /// with `LATERAL` so each candidate is looked up in turn, when the estimates say the block
    /// is smaller than the triple Oxigraph's optimizer would start from, and the optimizer
    /// would not start from the block itself (it guesses triple sizes from their constants
    /// alone, so a block of a few thousand rows loses to `?x a ex:Class`). Only plain triples
    /// are moved under the `LATERAL`, where binding the block's variables first cannot change
    /// their solutions.
    /// With `force`, the block is pinned whatever the estimates.
    fn pin(
        &mut self,
        blocks: Vec<GraphPattern>,
        inner: GraphPattern,
        force: bool,
    ) -> (Vec<GraphPattern>, GraphPattern) {
        let [
            GraphPattern::Values {
                variables,
                bindings,
            },
        ] = blocks.as_slice()
        else {
            return (blocks, inner);
        };
        let rows = bindings.len();
        let mut parts = Vec::new();
        cost::join_parts(&inner, &mut parts);
        let start: HashSet<cost::Name> = variables.iter().map(cost::var_name).collect();
        let (taken, _) = cost::connected(&parts, &start);
        let mut triples = Vec::new();
        let mut rest = Vec::new();
        for (part, taken) in parts.into_iter().zip(taken) {
            match part {
                GraphPattern::Bgp { patterns } if taken && patterns.len() == 1 => {
                    triples.extend(patterns);
                }
                _ if taken => return (blocks, inner),
                other => rest.push(other),
            }
        }
        // The optimizer starts from the triple it guesses smallest (the first of equals).
        let Some(first) = triples
            .iter()
            .min_by_key(|t| cost::optimizer_guess(t))
            .cloned()
        else {
            return (blocks, inner);
        };
        if !force && rows <= cost::optimizer_guess(&first) {
            return (blocks, inner);
        }
        let all_graphs = self.scoped > 0;
        let mut first_rows = match self.estimator.triple(&first, all_graphs) {
            Some(r) => r,
            None if force => f64::NAN,
            None => return (blocks, inner),
        };
        // Triples that only the block connects (the two sides of a join): the optimizer
        // joins each group on its own and then takes their cartesian product.
        let groups = self.unconnected_rows(&triples, all_graphs);
        if groups.len() > 1 {
            first_rows = groups.iter().product();
        }
        if !force && rows as f64 >= first_rows {
            return (blocks, inner);
        }
        self.stats.pinned += 1;
        if !first_rows.is_nan() {
            self.stats.decisions.push(Decision::Pin {
                variables: variables.clone(),
                rows,
                start: first.to_string(),
                start_rows: first_rows,
            });
        }
        #[allow(clippy::expect_used, reason = "blocks was matched as one block above")]
        let block = blocks.into_iter().next().expect("one block");
        let pinned = GraphPattern::Lateral {
            left: Box::new(block),
            right: Box::new(bgp(triples)),
        };
        let rest = cost::rejoin(rest).unwrap_or_else(|| bgp(Vec::new()));
        (vec![pinned], rest)
    }

    /// Estimated rows of each group of `triples` connected through shared names (`[]` if
    /// one cannot be estimated).
    fn unconnected_rows(&mut self, triples: &[TriplePattern], all_graphs: bool) -> Vec<f64> {
        let parts: Vec<GraphPattern> = triples.iter().map(|t| bgp(vec![t.clone()])).collect();
        let mut done = vec![false; parts.len()];
        let mut out = Vec::new();
        while let Some(i) = done.iter().position(|d| !d) {
            let (group, _) = cost::connected(&parts, &cost::names(&parts[i]));
            let members: Vec<GraphPattern> = parts
                .iter()
                .zip(&group)
                .filter(|(_, g)| **g)
                .map(|(p, _)| p.clone())
                .collect();
            for (d, g) in done.iter_mut().zip(&group) {
                *d |= *g;
            }
            let Some(rows) =
                cost::rejoin(members).and_then(|p| self.estimator.rows(&p, all_graphs))
            else {
                return Vec::new();
            };
            out.push(rows);
        }
        out
    }

    /// The geometries `x` takes in the rows of the join blocks made so far, when they bind it:
    /// as a variable of a block, or through its side in `inner` (the operands connected to
    /// it, not to `y`), which shares a variable with a block, such as the feature whose
    /// geometry it is (#1478). `None` when no block binds it, or the evaluation fails.
    fn bound_values(
        &mut self,
        x: &Variable,
        y: &Variable,
        blocks: &[GraphPattern],
        inner: &GraphPattern,
    ) -> Option<LiteralSet> {
        if self.scoped > 0 {
            return None;
        }
        let pattern = match blocks.iter().find(|b| in_scope(b).contains(x)) {
            Some(block) => block.clone(),
            None => {
                let side = side(inner, x, y)?;
                let names = in_scope(&side);
                let linked: Vec<GraphPattern> = blocks
                    .iter()
                    .filter(|b| !in_scope(b).is_disjoint(&names))
                    .cloned()
                    .collect();
                if linked.is_empty() {
                    return None;
                }
                linked.into_iter().rev().fold(side, |acc, b| join(b, acc))
            }
        };
        self.stats.sides_evaluated += 1;
        let values = self.ctx.values_of(&pattern, x)?;
        Some(
            values
                .into_iter()
                .filter_map(|t| match t {
                    Term::Literal(l) => Some(l),
                    _ => None,
                })
                .collect(),
        )
    }

    /// Tells the query (#1763) that `plan`, which found nothing, compares geometries of one
    /// coordinate system, when those that `vars` take in `inner` are in another one than the
    /// constant's or, for a join, in several: the index passes over them, so no function is
    /// called that would say so. Other geometries of the store are not a reason (#1928).
    fn note_left_out(
        &self,
        index: &SpatialIndex,
        plan: &Plan,
        constant: Option<&Geom>,
        vars: &[&Variable],
        inner: &GraphPattern,
    ) {
        let Some(notes) = mixed_crs_notes().filter(|_| !plan.crosses_crs()) else {
            return;
        };
        let mut one = constant.map(|g| g.crs.clone());
        // Nothing to look up when the whole store has one system.
        let spaces = index.spaces();
        let Some(first) = one.as_ref().or_else(|| spaces.first().map(|(c, _)| c)) else {
            return;
        };
        if spaces.iter().all(|(c, _)| same_space(c, first)) {
            return;
        }
        let Some(sources) = sources(inner) else {
            return;
        };
        for var in vars {
            let (Some(mut pattern), _) = component(&sources, var) else {
                continue;
            };
            if !in_scope(&pattern).contains(var) {
                continue;
            }
            let named = |name: spargebra::term::NamedNodePattern, p| GraphPattern::Graph {
                name,
                inner: Box::new(p),
            };
            // What a dataset merges is read graph by graph: enough for a sample.
            if self.graphs.is_empty()
                && let Some(from) = &self.from
            {
                let each = from.iter().take(SYSTEMS_GRAPHS);
                let Some(all) = each
                    .map(|g| named(g.clone().into(), pattern.clone()))
                    .reduce(|a, b| GraphPattern::Union {
                        left: Box::new(a),
                        right: Box::new(b),
                    })
                else {
                    continue;
                };
                pattern = all;
            }
            for name in self.graphs.iter().rev() {
                pattern = named(name.clone(), pattern);
            }
            let sample = GraphPattern::Slice {
                inner: Box::new(GraphPattern::Project {
                    inner: Box::new(pattern),
                    variables: vec![(*var).clone()],
                }),
                start: 0,
                length: Some(SYSTEMS_SAMPLE),
            };
            for t in self.ctx.values_of(&sample, var).into_iter().flatten() {
                let Some(g) = parse_wkt_literal(&t) else {
                    continue;
                };
                match &one {
                    None => one = Some(g.crs.clone()),
                    Some(one) if !same_space(&g.crs, one) => return notes.note(&g.crs, one),
                    Some(_) => {}
                }
            }
        }
    }

    fn filter(&mut self, expr: Expression, inner: GraphPattern) -> GraphPattern {
        let mut conjuncts = Vec::new();
        split_and(expr.clone(), &mut conjuncts);
        // The calls inside the tests by names of their own, so that a join can compute one as
        // it does a BIND; a test left to the FILTER gets its call back.
        let mut calls = HashMap::new();
        let expr = calls_named(&expr, &mut || self.fresh(), &mut calls);
        let unnamed = |e: Expression| {
            if calls.is_empty() {
                return e;
            }
            let calls = Fixed {
                constants: calls.clone(),
                ..Fixed::default()
            };
            calls.substitute(&e)
        };
        let mut found = Vec::new();
        plans(&expr, &mut found);
        for plan in &mut found {
            plan.keep_to(&self.limits);
        }
        // Constant tests first: they are cheaper, and their candidates narrow the joins.
        found.sort_by_key(|p| matches!(p.shape(), Some(Shape::Join { .. })));
        let mut known: HashMap<Variable, LiteralSet> = HashMap::new();
        let mut left = Vec::new();
        let mut blocks = Vec::new();
        // The join sides a materialized block binds: dropped from `inner`.
        let mut consumed: Vec<GraphPattern> = Vec::new();
        // Conjuncts whose candidates are all in a VALUES block, each tested exactly: every
        // row the block lets through passes them, so the FILTER need not test them again.
        let mut answered: Vec<&Expression> = Vec::new();
        // No spatial test, no index, or a cancelled query: nothing to rewrite (and no index to
        // build).
        let predicates = if found.is_empty() || self.ctx.cancelled() {
            None
        } else {
            self.ctx
                .indexed_predicates()
                .or_else(|| self.index().map(|i| i.predicates().clone()))
        };
        let Some(predicates) = predicates else {
            return GraphPattern::Filter {
                expr: unnamed(expr),
                inner: Box::new(inner),
            };
        };
        let binds = |var: &Variable| binds_geometry(&inner, var, &predicates);
        // The group with a BIND on its side of the join, once a join was made so.
        let mut split: Option<GraphPattern> = None;
        // The rows of the join blocks so far, which together stay under `MAX_SWEEP_PAIRS`.
        let mut pairs_total = 0usize;
        let started = Instant::now();
        for plan in &found {
            match plan.shape() {
                Some(Shape::Constant { var, constant }) if binds(&var) => {
                    if !self.worth_injecting(plan, &var, &constant, &inner) {
                        left.push((plan, var));
                        continue;
                    }
                    if let Some((index, slots)) = self.constant_candidates(plan, &constant) {
                        if slots.is_empty() {
                            self.note_left_out(
                                &index,
                                plan,
                                parse_wkt_literal(&constant).as_deref(),
                                &[&var],
                                &inner,
                            );
                        }
                        // Within the query memory (#1551): a block of literals is copied on
                        // its way to the evaluator, none of it counted there. Past it the
                        // candidates join as a table of their term ids, 8 bytes each
                        // (#1556), or, without ids or past the limit even so, the FILTER
                        // tests the rows.
                        let budget = self.ctx.query_memory();
                        let mut bytes = 0usize;
                        let mut found = Vec::with_capacity(slots.len());
                        for &slot in &slots {
                            let literal = index.slot_literal(slot);
                            bytes += literal_bytes(literal);
                            if budget.is_some_and(|b| {
                                (self.injected + bytes).saturating_mul(VALUES_COPIES) > b
                            }) {
                                found.clear();
                                break;
                            }
                            found.push(literal.clone());
                        }
                        if found.len() < slots.len() {
                            let block = self.id_block(&index, &slots, &var, budget);
                            note_slow(started, || match &block {
                                Some(_) => {
                                    format!("{} as term ids: past the query memory", plan.conjunct)
                                }
                                None => format!(
                                    "{} left to the FILTER: past the query memory",
                                    plan.conjunct
                                ),
                            });
                            self.stats.values_over_memory += 1;
                            match block {
                                Some(block) => {
                                    answered.push(&plan.conjunct);
                                    blocks.push(block);
                                }
                                None => left.push((plan, var)),
                            }
                            continue;
                        }
                        self.injected += bytes;
                        answered.push(&plan.conjunct);
                        let set: LiteralSet = found.into_iter().collect();
                        let set = match known.remove(&var) {
                            Some(prev) => prev.intersection(&set).cloned().collect(),
                            None => set,
                        };
                        known.insert(var, set);
                    }
                }
                Some(Shape::Join { a, b }) if sub_select_gives(&inner, &a, &b) => {}
                Some(Shape::Join { a, b }) if binds(&a) && binds(&b) => {
                    let inner = split.as_ref().unwrap_or(&inner);
                    // A join after another (a chain, or the relation closing a cycle, #1478):
                    // a side an earlier block binds probes the index with that block's
                    // geometries only, and the new block joins the earlier one on it.
                    let mut given = known.clone();
                    let mut linked = Vec::new();
                    if !blocks.is_empty() {
                        if pairs_total >= MAX_SWEEP_PAIRS {
                            note_slow(started, || {
                                format!("{} left to the FILTER: the blocks are full", plan.conjunct)
                            });
                            continue;
                        }
                        for (x, y) in [(&a, &b), (&b, &a)] {
                            if let Some(set) = self.bound_values(x, y, &blocks, inner) {
                                linked.push(x.clone());
                                given.insert(x.clone(), set);
                            }
                        }
                    }
                    // A block left out below takes its distances with it: its BIND stays, and
                    // that of an earlier join's block is still bound there.
                    let bound = self.distance_bound.clone();
                    self.met = true;
                    if let Some((values, sides)) =
                        self.join_values(plan, (&a, &b), inner, &given, &left, &conjuncts, None)
                    {
                        if !self.met
                            && let Some(index) = self.index()
                        {
                            self.note_left_out(&index, plan, None, &[&a, &b], inner);
                        }
                        // The block must bind what links it, or the join would not hold.
                        let scope = in_scope(&values);
                        if !linked.iter().all(|v| scope.contains(v)) {
                            self.distance_bound = bound;
                            continue;
                        }
                        let rows = block_rows(&values);
                        if !blocks.is_empty() && pairs_total.saturating_add(rows) > MAX_SWEEP_PAIRS
                        {
                            note_slow(started, || {
                                format!("{} left to the FILTER: {rows} more pairs", plan.conjunct)
                            });
                            self.distance_bound = bound;
                            continue;
                        }
                        pairs_total = pairs_total.saturating_add(rows);
                        answered.push(&plan.conjunct);
                        blocks.push(values);
                        consumed.extend(sides);
                    }
                }
                // A geometry computed by a BIND, or both. Only as the first join: a later one
                // would have to join the blocks before it.
                Some(Shape::Join { a, b }) if blocks.is_empty() => {
                    let sides = if binds(&a) {
                        (&b, &a, true)
                    } else {
                        (&a, &b, binds(&b))
                    };
                    let mut named: Option<GraphPattern> = None;
                    for v in [sides.0, sides.1] {
                        if let Some(call) = calls.get(v) {
                            // Written in the test alone, so the block need not bind it.
                            self.mentions.insert(v.as_str().to_owned(), 2);
                            named = Some(GraphPattern::Extend {
                                inner: Box::new(named.unwrap_or_else(|| inner.clone())),
                                variable: v.clone(),
                                expression: call.clone(),
                            });
                        }
                    }
                    let inner = named.as_ref().unwrap_or(&inner);
                    if let Some((values, sides, group)) =
                        self.join_computed(plan, sides, inner, &known, &left, &conjuncts)
                    {
                        pairs_total = block_rows(&values);
                        answered.push(&plan.conjunct);
                        blocks.push(values);
                        consumed.extend(sides);
                        split = Some(group);
                    }
                }
                _ => {}
            }
        }
        let mut known: Vec<(Variable, LiteralSet)> = known.into_iter().collect();
        known.sort_by(|x, y| x.0.as_str().cmp(y.0.as_str()));
        for (var, set) in known {
            let mut set: Vec<Literal> = set.into_iter().collect();
            set.sort_by(|x, y| x.value().cmp(y.value()));
            blocks.insert(
                0,
                GraphPattern::Values {
                    variables: vec![var],
                    bindings: set
                        .into_iter()
                        .map(|l| vec![Some(GroundTerm::Literal(l))])
                        .collect(),
                },
            );
        }
        let inner = split.unwrap_or(inner);
        let inner = if blocks.is_empty() {
            inner
        } else {
            // A block that binds one side from its rows has a row per pair: the other side is
            // looked up from it, never the block scanned per row of that side.
            let force = !consumed.is_empty();
            let inner = if force {
                without_parts(inner, &consumed)
            } else {
                inner
            };
            let (blocks, inner) = self.pin(blocks, inner, force);
            join_after(blocks, inner)
        };
        self.stats.answered += answered.len();
        match without_conjuncts(expr.clone(), &answered) {
            Some(expr) => GraphPattern::Filter {
                expr: unnamed(expr),
                inner: Box::new(inner),
            },
            None => inner,
        }
    }

    /// The geometry literal(s) of a feature or geometry `node`, bound to `w`: a geometry's
    /// own, a feature's default geometry, or, for a feature without one, its geometries. With
    /// `one`, only the geometry [`Self::chosen`] picks of those (#526), so that a value
    /// computed from a feature's geometry (a virtual property) is one value, not one per CRS.
    ///
    /// With `near`, the patterns beside it are part of each lookup, so that it starts from the
    /// nodes they leave rather than from every geometry (#2287).
    fn geometry_of(
        &mut self,
        node: &TermPattern,
        w: &Variable,
        one: bool,
        near: Option<&Near>,
    ) -> GraphPattern {
        let bgp = |patterns| near_bgp(near, patterns);
        let wv = TermPattern::Variable(w.clone());
        let gvar = self.fresh();
        if !one {
            self.unread.insert(gvar.clone());
        }
        let g = TermPattern::Variable(gvar.clone());
        let d = TermPattern::Variable(self.fresh());
        let direct = bgp(vec![triple(node.clone(), AS_WKT, wv.clone())]);
        let default = bgp(vec![
            triple(node.clone(), &format!("{GEO}hasDefaultGeometry"), g.clone()),
            triple(g.clone(), AS_WKT, wv.clone()),
        ]);
        // Any geometry, for features without a default geometry.
        let geometries = bgp(vec![
            triple(node.clone(), &format!("{GEO}hasGeometry"), g.clone()),
            triple(g, AS_WKT, wv),
        ]);
        // Without default geometries in the store, any geometry of a feature is one it has.
        let defaults_given = self.ctx.has_predicate(&format!("{GEO}hasDefaultGeometry"));
        let geometries = match one.then(|| self.chosen(node, &gvar, w)).flatten() {
            Some(better) => GraphPattern::Filter {
                expr: Expression::Not(Box::new(Expression::Exists(Box::new(better)))),
                inner: Box::new(geometries),
            },
            None => geometries,
        };
        if !defaults_given {
            return union(direct, geometries);
        }
        let defaults = bgp(vec![triple(
            node.clone(),
            &format!("{GEO}hasDefaultGeometry"),
            d,
        )]);
        // Inside EXISTS, `node` is usually bound by the outer row: a lookup is the cheaper.
        let any = if matches!(node, TermPattern::Variable(_)) && self.exists == 0 {
            // MINUS rather than FILTER NOT EXISTS: one anti-join instead of a lookup per
            // row (100x faster on large joins). They agree because `node` is on both sides.
            GraphPattern::Minus {
                left: Box::new(geometries),
                right: Box::new(defaults),
            }
        } else {
            // A constant shares no variable, so MINUS would remove nothing.
            GraphPattern::Filter {
                expr: Expression::Not(Box::new(Expression::Exists(Box::new(defaults)))),
                inner: Box::new(geometries),
            }
        };
        union(union(direct, default), any)
    }

    /// Another geometry of the feature `node` that comes before its geometry `g` (with the
    /// literal `w`), the pattern a chosen geometry has none of (#526). Of a feature's
    /// geometries, without a default geometry, the first is: a source geometry before one
    /// with `prov:wasDerivedFrom`; then the smaller `geo:hasMetricSpatialAccuracy` (one
    /// without it last); then the one with the most coordinates; then by the text of its
    /// literal, then by its IRI. None for a blank node `node`, which a pattern of its own
    /// would read as another node. Two blank-node geometries with the same literal tie on every
    /// key: such a feature still gives its (same) value twice.
    fn chosen(&mut self, node: &TermPattern, g: &Variable, w: &Variable) -> Option<GraphPattern> {
        let node = match node {
            TermPattern::NamedNode(n) => n.to_string(),
            TermPattern::Variable(v) => v.to_string(),
            _ => return None,
        };
        let (b, bw, ba, ga) = (self.fresh(), self.fresh(), self.fresh(), self.fresh());
        let (bx, gx) = (self.fresh(), self.fresh());
        let key = |x: &Variable, xw: &Variable, xa: &Variable, xx: &Variable| {
            [
                format!("IF(EXISTS {{ {x} <{PROV}wasDerivedFrom> {xx} }}, 1, 0)"),
                format!("COALESCE(<{XSD}double>({xa}), 1e308)"),
                format!("COALESCE(-<{ST}ST_NPoints>({xw}), 0)"),
                format!("STR({xw})"),
                format!("COALESCE(STR({x}), \"\")"),
            ]
        };
        let (kb, kg) = (key(&b, &bw, &ba, &bx), key(g, w, &ga, &gx));
        // (kb[0] < kg[0]) || (kb[0] = kg[0] && (… the next key …)).
        let mut before = format!("({} < {})", kb[4], kg[4]);
        for i in (0..4).rev() {
            before = format!(
                "(({b_} < {g_}) || ({b_} = {g_} && {before}))",
                b_ = kb[i],
                g_ = kg[i]
            );
        }
        let text = format!(
            "SELECT * WHERE {{ {node} <{GEO}hasGeometry> {b} . {b} <{AS_WKT}> {bw} . \
             OPTIONAL {{ {b} <{GEO}hasMetricSpatialAccuracy> {ba} }} \
             OPTIONAL {{ {g} <{GEO}hasMetricSpatialAccuracy> {ga} }} \
             FILTER({b} != {g} && {before}) }}"
        );
        match spargebra::SparqlParser::new().parse_query(&text) {
            Ok(Query::Select { pattern, .. }) => Some(match pattern {
                GraphPattern::Project { inner, .. } => *inner,
                other => other,
            }),
            _ => None,
        }
    }

    fn relation_call(relation: &str, a: &Variable, b: &Variable) -> Expression {
        Expression::FunctionCall(
            Function::Custom(oxigraph::model::NamedNode::new_unchecked(format!(
                "{GEOF}{relation}"
            ))),
            vec![
                Expression::Variable(a.clone()),
                Expression::Variable(b.clone()),
            ],
        )
    }

    /// A BGP with GeoSPARQL relation triples (`?a geo:sfIntersects ?b`), per the Query Rewrite
    /// Extension: a relation holds between features (through their default geometry, or any
    /// geometry if they have none) and between geometries. The other triples stay in the same
    /// group, so they restrict which geometries the spatial test (and its index lookup) sees.
    fn bgp(&mut self, patterns: Vec<TriplePattern>) -> GraphPattern {
        self.seeded_bgp(patterns, None)
    }

    /// [`Self::bgp`], with `seeds` (VALUES of the group, of distinct rows with every value
    /// bound) joined ahead of its relation triples' lookups, so that their tests are planned
    /// from the seeds as in the FILTER form (#1518).
    fn seeded_bgp(
        &mut self,
        patterns: Vec<TriplePattern>,
        seeds: Option<GraphPattern>,
    ) -> GraphPattern {
        let (virtuals, patterns): (Vec<_>, Vec<_>) = patterns
            .into_iter()
            .partition(|t| virtual_function(t).is_some());
        // The computed triples are patterns of their own: a blank node that links them to the
        // others (`?f geo:hasGeometry/geo:hasMetricLength ?l`) would be another one in each
        // (#1743). As variables, blank nodes link them; the query's `SELECT` leaves them out.
        let (virtuals, patterns) = if virtuals.is_empty() {
            (virtuals, patterns)
        } else {
            let mut blank = HashMap::new();
            let virtuals = self.blank_nodes_named(virtuals, &mut blank);
            (virtuals, self.blank_nodes_named(patterns, &mut blank))
        };
        // Without relation triples, the group is a set of rows: joined into the lookups of each
        // computed triple, it gives the same rows as beside them. Inside EXISTS, the outer row
        // binds the subject already.
        let near = (self.exists == 0
            && !virtuals.is_empty()
            && (seeds.is_some() || !patterns.is_empty())
            && !patterns
                .iter()
                .any(|t| is_relation(t) || has_triple_term(t)))
        .then(|| Near::new(seeds.clone(), patterns.clone()));
        let (near_ones, others): (Vec<_>, Vec<_>) = virtuals.into_iter().partition(|t| {
            let has = |x: &TermPattern| {
                matches!((&near, x), (Some(n), TermPattern::Variable(v)) if n.scope.contains(v))
            };
            has(&t.subject) && !has(&t.object)
        });
        let mut out = None;
        for t in near_ones {
            let p = self.virtual_property(&t, near.as_ref());
            out = Some(match out {
                None => p,
                Some(o) => join(o, p),
            });
        }
        let mut out = match out {
            Some(p) => p,
            None => self.relation_bgp(patterns, seeds),
        };
        for t in others {
            out = join(out, self.virtual_property(&t, None));
        }
        out
    }

    /// `patterns` with each blank node as a fresh variable, the same one wherever `blank` has
    /// its label already.
    fn blank_nodes_named(
        &mut self,
        patterns: Vec<TriplePattern>,
        blank: &mut HashMap<String, Variable>,
    ) -> Vec<TriplePattern> {
        let mut named = |t: TermPattern| match t {
            TermPattern::BlankNode(b) => TermPattern::Variable(
                blank
                    .entry(b.as_str().to_owned())
                    .or_insert_with(|| self.fresh())
                    .clone(),
            ),
            other => other,
        };
        patterns
            .into_iter()
            .map(|t| TriplePattern {
                subject: named(t.subject),
                predicate: t.predicate,
                object: named(t.object),
            })
            .collect()
    }

    /// A virtual property triple (`?g geo:hasMetricLength ?l`): the value is computed from the
    /// subject's geometry (its default geometry, for a feature), unless the data asserts the
    /// property for that subject, in which case the asserted value is used. With `near`, joined
    /// to those patterns.
    fn virtual_property(&mut self, t: &TriplePattern, near: Option<&Near>) -> GraphPattern {
        let bgp = |patterns| near_bgp(near, patterns);
        let Some((property, function)) = virtual_function(t) else {
            return bgp(vec![t.clone()]);
        };
        self.stats.virtual_properties += 1;
        let w = self.fresh();
        let value = Expression::FunctionCall(
            Function::Custom(oxigraph::model::NamedNode::new_unchecked(format!(
                "{GEOF}{function}"
            ))),
            vec![Expression::Variable(w.clone())],
        );
        let geometry = self.geometry_of(&t.subject, &w, true, near);
        let computed = match &t.object {
            TermPattern::Variable(v) => GraphPattern::Extend {
                inner: Box::new(geometry),
                variable: v.clone(),
                expression: value,
            },
            constant => {
                let constant = match constant {
                    TermPattern::NamedNode(n) => Expression::NamedNode(n.clone()),
                    TermPattern::Literal(l) => Expression::Literal(l.clone()),
                    // Blank nodes and triple terms never equal a computed literal.
                    _ => return bgp(vec![t.clone()]),
                };
                GraphPattern::Filter {
                    expr: Expression::Equal(Box::new(value), Box::new(constant)),
                    inner: Box::new(geometry),
                }
            }
        };
        let mut visible: Vec<Variable> = [&t.subject, &t.object]
            .into_iter()
            .filter_map(|p| match p {
                TermPattern::Variable(v) => Some(v.clone()),
                _ => None,
            })
            .chain(near.into_iter().flat_map(|n| n.scope.iter().cloned()))
            .collect();
        visible.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        visible.dedup();
        let computed = GraphPattern::Project {
            inner: Box::new(computed),
            variables: visible,
        };
        if !self.ctx.has_predicate(&format!("{GEO}{property}")) {
            return computed;
        }
        // Asserted values win: compute only for subjects without one.
        let any = TermPattern::Variable(self.fresh());
        let asserted = bgp(vec![triple(
            t.subject.clone(),
            &format!("{GEO}{property}"),
            any,
        )]);
        let computed = if matches!(t.subject, TermPattern::Variable(_)) {
            GraphPattern::Minus {
                left: Box::new(computed),
                right: Box::new(asserted),
            }
        } else {
            GraphPattern::Filter {
                expr: Expression::Not(Box::new(Expression::Exists(Box::new(asserted)))),
                inner: Box::new(computed),
            }
        };
        union(bgp(vec![t.clone()]), computed)
    }

    fn relation_bgp(
        &mut self,
        patterns: Vec<TriplePattern>,
        seeds: Option<GraphPattern>,
    ) -> GraphPattern {
        let seeded = |p: GraphPattern| match &seeds {
            Some(v) => join(v.clone(), p),
            None => p,
        };
        let relation = |t: &TriplePattern| match &t.predicate {
            NamedNodePattern::NamedNode(p) => p
                .as_str()
                .strip_prefix(GEO)
                .filter(|n| RELATIONS.contains(n) || NOT_INDEXABLE.contains(n))
                .map(str::to_owned),
            NamedNodePattern::Variable(_) => None,
        };
        if !patterns.iter().any(|t| relation(t).is_some()) {
            return seeded(bgp(patterns));
        }
        // Blank nodes as variables of their own (#1542): the DISTINCT below keeps the rows
        // that differ in them alone apart, and they are projected away after it.
        let mut blank: HashMap<String, Variable> = HashMap::new();
        let patterns = self.blank_nodes_named(patterns, &mut blank);
        let hidden: HashSet<Variable> = blank.into_values().collect();
        let original = seeded(bgp(patterns.clone()));
        let visible: Vec<Variable> = {
            let mut v: Vec<Variable> = in_scope(&original).into_iter().collect();
            v.sort_by(|a, b| a.as_str().cmp(b.as_str()));
            v
        };
        let (relations, plain): (Vec<_>, Vec<_>) =
            patterns.into_iter().partition(|t| relation(t).is_some());
        let mut inner = seeded(bgp(plain));
        let mut test: Option<Expression> = None;
        let mut asserted = false;
        for t in &relations {
            let Some(name) = relation(t) else {
                continue;
            };
            asserted |= self.ctx.has_predicate(&format!("{GEO}{name}"));
            let (wa, wb) = (self.fresh(), self.fresh());
            // Read by this test alone: a block of the pairs need not bind them, however often
            // the lookups below write them.
            self.mentions.insert(wa.as_str().to_owned(), 2);
            self.mentions.insert(wb.as_str().to_owned(), 2);
            inner = join(inner, self.geometry_of(&t.subject, &wa, false, None));
            inner = join(inner, self.geometry_of(&t.object, &wb, false, None));
            let call = Self::relation_call(&name, &wa, &wb);
            test = Some(match test {
                None => call,
                Some(prev) => Expression::And(Box::new(prev), Box::new(call)),
            });
            self.stats.triples += 1;
        }
        // Never None: the relations were checked to be there.
        let Some(test) = test else {
            return original;
        };
        let inferred = GraphPattern::Filter {
            expr: test,
            inner: Box::new(inner),
        };
        // Asserted relation triples count too.
        let body = if asserted {
            union(original, inferred)
        } else {
            inferred
        };
        // Inside EXISTS, the row's values are bound: the lookups and the test as they are.
        if self.exists > 0 {
            return body;
        }
        // The generated FILTER is itself a spatial test; plan it like any other.
        let body = self.walk_generated(body);
        let shown: Vec<Variable> = visible
            .iter()
            .filter(|v| !hidden.contains(*v))
            .cloned()
            .collect();
        let distinct = GraphPattern::Distinct {
            inner: Box::new(GraphPattern::Project {
                inner: Box::new(body),
                variables: visible,
            }),
        };
        if hidden.is_empty() {
            distinct
        } else {
            GraphPattern::Project {
                inner: Box::new(distinct),
                variables: shown,
            }
        }
    }

    /// A group (a join, flattened over its nested joins only) with a BGP of relation triples
    /// among its operands (#1518). The relation triples are rewritten with the siblings that
    /// narrow their sides, as the FILTER form plans its tests with the whole group: the other
    /// BGPs' triples join the relation BGP's, and VALUES are joined ahead of the geometry
    /// lookups. The rewrite ends in a DISTINCT, so a sibling joins it only when that keeps its
    /// own rows apart: a BGP without blank nodes, a VALUES of distinct rows with every value
    /// bound. The other operands stay outside, joined to the result.
    fn relation_group(&mut self, p: GraphPattern) -> GraphPattern {
        fn operands(p: GraphPattern, out: &mut Vec<GraphPattern>) {
            match p {
                GraphPattern::Join { left, right } => {
                    operands(*left, out);
                    operands(*right, out);
                }
                other => out.push(other),
            }
        }
        let mut ops = Vec::new();
        operands(p, &mut ops);
        let (mut triples, mut seeds, mut rest) = (Vec::new(), None, Vec::new());
        for op in ops {
            match op {
                GraphPattern::Bgp { patterns }
                    if patterns.iter().any(|t| is_relation(t) || is_virtual(t))
                        || !patterns.iter().any(has_blank_node) =>
                {
                    triples.extend(patterns);
                }
                GraphPattern::Values {
                    variables,
                    bindings,
                } if distinct_bound_rows(&bindings) => {
                    let v = GraphPattern::Values {
                        variables,
                        bindings,
                    };
                    seeds = Some(match seeds {
                        None => v,
                        Some(s) => join(s, v),
                    });
                }
                other => rest.push(other),
            }
        }
        let mut out = self.seeded_bgp(triples, seeds);
        for op in rest {
            let op = self.walk(op);
            out = join(out, op);
        }
        out
    }

    /// Walks a pattern this rewriter generated (its BGPs hold no relation triples to expand,
    /// except the original BGP kept for asserted triples, which must stay as it is).
    fn walk_generated(&mut self, p: GraphPattern) -> GraphPattern {
        match p {
            GraphPattern::Union { left, right } => GraphPattern::Union {
                left,
                right: Box::new(self.walk_generated(*right)),
            },
            GraphPattern::Filter { expr, inner } => self.filter(expr, *inner),
            other => other,
        }
    }

    /// A FILTER of a group with `OPTIONAL`s applies to the left join of the group and its
    /// optional parts. A spatial test reading only variables the left side binds in every row
    /// sees the same values before the left join (and before `BIND`s of other variables), so
    /// its conjuncts are planned there, on the join they test, rather than over an opaque left
    /// join (where they would test every row). The other conjuncts stay where they were.
    fn filter_below_optionals(&mut self, expr: Expression, inner: GraphPattern) -> GraphPattern {
        let mut conjuncts = Vec::new();
        split_and(expr.clone(), &mut conjuncts);
        let (mut spatial, mut rest) = (Vec::new(), Vec::new());
        let mut used = HashSet::new();
        for c in conjuncts {
            let mut found = Vec::new();
            plans(&c, &mut found);
            let mut vars = HashSet::new();
            if !found.is_empty() && expression_variables(&c, &mut vars) {
                used.extend(vars);
                spatial.push(c);
            } else {
                rest.push(c);
            }
        }
        let and = |cs: Vec<Expression>| {
            cs.into_iter()
                .reduce(|a, b| Expression::And(Box::new(a), Box::new(b)))
        };
        let Some(test) = and(spatial).filter(|_| below_optional(&inner, &used)) else {
            return self.filter(expr, inner);
        };
        let pushed = self.push_below_optionals(test, inner, &used);
        match and(rest) {
            Some(expr) => GraphPattern::Filter {
                expr,
                inner: Box::new(pushed),
            },
            None => pushed,
        }
    }

    /// Plans `test` (reading `used`) inside `p`, through `BIND`s of other variables and down the
    /// left side of left joins that bind `used` in every row.
    fn push_below_optionals(
        &mut self,
        test: Expression,
        p: GraphPattern,
        used: &HashSet<Variable>,
    ) -> GraphPattern {
        match p {
            GraphPattern::LeftJoin {
                left,
                right,
                expression,
            } if certain(&left).is_superset(used) => GraphPattern::LeftJoin {
                left: Box::new(self.push_below_optionals(test, *left, used)),
                right,
                expression,
            },
            GraphPattern::Extend {
                inner,
                variable,
                expression,
            } if !used.contains(&variable) => GraphPattern::Extend {
                inner: Box::new(self.push_below_optionals(test, *inner, used)),
                variable,
                expression,
            },
            p => match binds_last(p, used) {
                p @ GraphPattern::Extend { .. } if !binds_one_of(&p, used) => {
                    self.push_below_optionals(test, p, used)
                }
                p => self.filter(test, p),
            },
        }
    }

    /// The right side of `left OPTIONAL { right FILTER(tests) }`, or the pattern of an `EXISTS`
    /// for the rows of `left`, as a join of its own (#2437): a spatial test between a geometry
    /// of `left` and one of `right` was evaluated for every pair of them.
    ///
    /// The geometries of `left` go into the join as a sub-select of their distinct values, each
    /// of which gives its rows once, and the result meets the rows of `left` on them. It binds
    /// what `right` does and those variables of `left`, which are returned with it. `None`
    /// where the two sides share another variable (looked up from it, the rows are few), where
    /// `left` may leave the geometry unbound, or where the index answers no test of the join.
    fn beside(
        &mut self,
        left: &GraphPattern,
        right: &GraphPattern,
        tests: Vec<Expression>,
    ) -> Option<(GraphPattern, Vec<Variable>)> {
        if self.exists > 0
            || self.scoped > 0
            || self.beside >= MAX_BESIDE
            || !tests.iter().any(|t| joins_two(&with_calls_named(t)))
        {
            return None;
        }
        let (outer, inner) = (in_scope(left), in_scope(right));
        let in_right = mentions(right);
        if outer.iter().any(|v| in_right.contains_key(v.as_str())) {
            return None;
        }
        let mut read = HashSet::new();
        if !tests
            .iter()
            .all(|t| same_each_time(t) && expression_variables(t, &mut read))
        {
            return None;
        }
        let mut given: Vec<Variable> = read.difference(&inner).cloned().collect();
        given.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        let always = certain(left);
        if given.is_empty() || !given.iter().all(|v| always.contains(v)) {
            return None;
        }
        // The operands of `left` that bind them, together: two that nothing joins would give
        // every pair of their rows.
        let (mut parts, mut own) = (Vec::new(), Vec::new());
        if !at_least(left, &mut parts, &mut own) {
            return None;
        }
        let (taken, reached) = cost::connected(&parts, &HashSet::from([cost::var_name(&given[0])]));
        if !given.iter().all(|v| reached.contains(&cost::var_name(v))) {
            return None;
        }
        let parts = parts.into_iter().zip(taken).filter(|(_, t)| *t);
        let values = tested(parts.map(|(p, _)| p).collect(), own)?;
        let bound = certain(&values);
        if !given.iter().all(|v| bound.contains(v)) {
            return None;
        }
        let values = GraphPattern::Distinct {
            inner: Box::new(GraphPattern::Project {
                inner: Box::new(values),
                variables: given.clone(),
            }),
        };
        // Of `right`, what is read outside it: a geometry that only the test reads need not
        // leave the join.
        let in_tests = mentions(&all_of(tests.clone())?);
        let count = |m: &HashMap<String, usize>, v: &Variable| m.get(v.as_str()).copied();
        let mut variables: Vec<Variable> = inner
            .into_iter()
            .filter(|v| {
                let here = count(&in_right, v).unwrap_or(0) + count(&in_tests, v).unwrap_or(0);
                count(&self.mentions, v).is_none_or(|all| all > here)
            })
            .collect();
        variables.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        variables.extend(given.iter().cloned());

        let given_values = mentions(&values);
        let pairs = joined_below(values, right.clone(), tests)?;
        let before = (self.stats.clone(), self.injected, self.mentions.clone());
        for (v, n) in given_values
            .into_iter()
            .chain(variables.iter().map(|v| (v.as_str().to_owned(), 1)))
        {
            *self.mentions.entry(v).or_insert(0) += n;
        }
        let pairs = GraphPattern::Project {
            inner: Box::new(pairs),
            variables,
        };
        let tests = pair_tests(&pairs);
        self.beside += 1;
        let pairs = self.walk(pairs);
        self.beside -= 1;
        if pair_tests(&pairs) < tests {
            return Some((pairs, given));
        }
        (self.stats, self.injected, self.mentions) = before;
        None
    }

    /// The tests of a FILTER over `inner` that are an `EXISTS` or `NOT EXISTS` with a spatial
    /// test between a geometry of `inner` and one of its own, planned as joins (see
    /// [`Self::beside`]): the other tests, and for each of them the values of `inner` for which
    /// it has a row, with whether those rows stay or go.
    fn exists_beside(
        &mut self,
        expr: Expression,
        inner: &GraphPattern,
    ) -> (Option<Expression>, Vec<(GraphPattern, bool)>) {
        let mut conjuncts = Vec::new();
        split_and(expr, &mut conjuncts);
        let pattern = |c: &Expression| match c {
            Expression::Exists(p) => Some((p.clone(), true)),
            Expression::Not(e) => match &**e {
                Expression::Exists(p) => Some((p.clone(), false)),
                _ => None,
            },
            _ => None,
        };
        let (exists, mut rest): (Vec<_>, Vec<_>) =
            conjuncts.into_iter().partition(|c| pattern(c).is_some());
        let left = match all_of(rest.clone()) {
            Some(expr) if !exists.is_empty() => GraphPattern::Filter {
                expr,
                inner: Box::new(inner.clone()),
            },
            _ => inner.clone(),
        };
        let mut found = Vec::new();
        for c in exists {
            let planned = match pattern(&c) {
                Some((p, stay)) => match *p {
                    GraphPattern::Filter { expr, inner } => {
                        let mut tests = Vec::new();
                        split_and(expr, &mut tests);
                        self.beside(&left, &inner, tests).map(|p| (p, stay))
                    }
                    _ => None,
                },
                None => None,
            };
            match planned {
                Some(((pairs, variables), stay)) => found.push((
                    GraphPattern::Distinct {
                        inner: Box::new(GraphPattern::Project {
                            inner: Box::new(pairs),
                            variables,
                        }),
                    },
                    stay,
                )),
                None => rest.push(c),
            }
        }
        (all_of(rest), found)
    }

    /// `e` with the patterns of its `EXISTS` rewritten as any other: relation triples in
    /// `FILTER (NOT) EXISTS { ?g geo:sfWithin ?r }` are inferred too.
    fn walk_exists(&mut self, e: Expression) -> Expression {
        use Expression as E;
        let mut w = |e: Box<E>| Box::new(self.walk_exists(*e));
        match e {
            E::Exists(p) => {
                self.exists += 1;
                let p = self.walk(*p);
                self.exists -= 1;
                E::Exists(Box::new(p))
            }
            E::Or(a, b) => E::Or(w(a), w(b)),
            E::And(a, b) => E::And(w(a), w(b)),
            E::Equal(a, b) => E::Equal(w(a), w(b)),
            E::SameTerm(a, b) => E::SameTerm(w(a), w(b)),
            E::Greater(a, b) => E::Greater(w(a), w(b)),
            E::GreaterOrEqual(a, b) => E::GreaterOrEqual(w(a), w(b)),
            E::Less(a, b) => E::Less(w(a), w(b)),
            E::LessOrEqual(a, b) => E::LessOrEqual(w(a), w(b)),
            E::Add(a, b) => E::Add(w(a), w(b)),
            E::Subtract(a, b) => E::Subtract(w(a), w(b)),
            E::Multiply(a, b) => E::Multiply(w(a), w(b)),
            E::Divide(a, b) => E::Divide(w(a), w(b)),
            E::UnaryPlus(a) => E::UnaryPlus(w(a)),
            E::UnaryMinus(a) => E::UnaryMinus(w(a)),
            E::Not(a) => E::Not(w(a)),
            E::If(a, b, c) => E::If(w(a), w(b), w(c)),
            E::In(a, list) => {
                let a = w(a);
                E::In(a, list.into_iter().map(|e| self.walk_exists(e)).collect())
            }
            E::Coalesce(list) => {
                E::Coalesce(list.into_iter().map(|e| self.walk_exists(e)).collect())
            }
            E::FunctionCall(f, args) => {
                E::FunctionCall(f, args.into_iter().map(|e| self.walk_exists(e)).collect())
            }
            other => other,
        }
    }

    fn walk(&mut self, p: GraphPattern) -> GraphPattern {
        use GraphPattern as G;
        let b = |p: GraphPattern| Box::new(p);
        match p {
            G::Bgp { patterns } => self.bgp(patterns),
            G::Filter { expr, inner } if self.exists > 0 => G::Filter {
                expr: self.walk_exists(expr),
                inner: b(self.walk(*inner)),
            },
            G::Filter { expr, inner } => {
                let (expr, found) = self.exists_beside(expr, &inner);
                if !found.is_empty() {
                    let rows = self.walk(match expr {
                        Some(expr) => G::Filter { expr, inner },
                        None => *inner,
                    });
                    return found.into_iter().fold(rows, |rows, (values, stay)| {
                        if stay {
                            join(rows, values)
                        } else {
                            G::Minus {
                                left: b(rows),
                                right: b(values),
                            }
                        }
                    });
                }
                let Some(expr) = expr else {
                    return self.walk(*inner);
                };
                let expr = self.walk_exists(expr);
                // A distance, its bound or its unit given through a BIND or a one-row VALUES
                // of the group is read as written in the FILTER (#727), so the tests below
                // find it; the BINDs stay and bind their variables as before.
                let fixed = Fixed::of(&inner);
                let expr = if fixed.is_empty() {
                    expr
                } else {
                    fixed.substitute(&expr)
                };
                // The FILTER now reads the geometries of those distances too, beside the BINDs
                // (#1690): one more mention each, or a join would leave out a geometry that
                // only a BIND reads, and the BIND would leave its variable unbound.
                let mut read = HashSet::new();
                for call in fixed.distances.values() {
                    expression_variables(call, &mut read);
                }
                for v in read {
                    if let Some(n) = self.mentions.get_mut(v.as_str()) {
                        *n += 1;
                    }
                }
                let mut inner = *inner;
                let Some(expr) = tests_into_groups(expr, &mut inner) else {
                    return self.walk(inner);
                };
                let inner = self.walk(inner);
                // A FILTER applies to its whole group, BINDs included. The tests that do not
                // read a BIND are applied before it, so that the spatial ones see the group's
                // join itself (and its two sides apart) rather than an opaque BIND over it.
                let (expr, inner, above) = tests_below_binds(expr, inner);
                // A distance BIND among them whose call a join on term ids compares: the join
                // binds its variable to the distances it measured, and the BIND is dropped
                // rather than computing them again (#1016).
                let distance_binds = above
                    .iter()
                    .filter_map(|step| {
                        let Above::Bind(v, e) = step else { return None };
                        let call = fixed.distances.get(v).filter(|c| *c == e)?;
                        Some((v.clone(), fixed.substitute(call)))
                    })
                    .collect();
                let outer = (
                    std::mem::replace(&mut self.distance_binds, distance_binds),
                    self.distance_bound.take(),
                );
                let mut out = self.filter_below_optionals(expr, inner);
                let bound = std::mem::replace(&mut self.distance_bound, outer.1);
                self.distance_binds = outer.0;
                for step in above.into_iter().rev() {
                    out = match step {
                        Above::Bind(variable, _) if bound.as_ref() == Some(&variable) => out,
                        Above::Bind(variable, expression) => G::Extend {
                            inner: b(out),
                            variable,
                            expression,
                        },
                        Above::Test(expr) => self.filter(expr, out),
                    };
                }
                out
            }
            G::Join { left, right } => match linked_through_paths(G::Join { left, right }) {
                // Inside EXISTS, the relation's lookups are evaluated for each row of the rest
                // of the group (LATERAL), with its values bound, rather than for every
                // geometry of the store and then joined.
                G::Join { left, right }
                    if self.exists > 0 && (has_relation(&left) != has_relation(&right)) =>
                {
                    let (rest, relation) = if has_relation(&right) {
                        (left, right)
                    } else {
                        (right, left)
                    };
                    G::Lateral {
                        left: b(self.walk(*rest)),
                        right: b(self.walk(*relation)),
                    }
                }
                G::Join { left, right }
                    if self.exists == 0
                        && [&left, &right]
                            .iter()
                            .any(|p| has_triple(p, |t| is_relation(t) || is_virtual(t))) =>
                {
                    self.relation_group(G::Join { left, right })
                }
                G::Join { left, right } => G::Join {
                    left: b(self.walk(*left)),
                    right: b(self.walk(*right)),
                },
                other => self.walk(other),
            },
            G::LeftJoin {
                left,
                right,
                expression,
            } => {
                // The tests that only read `right`, or that join its geometries to those of
                // `left`, hold inside `right` as well; the others are left to the OPTIONAL.
                let mut conjuncts = Vec::new();
                if let Some(e) = &expression {
                    split_and(e.clone(), &mut conjuncts);
                }
                let own = in_scope(&right);
                let (tests, rest): (Vec<_>, Vec<_>) = conjuncts.into_iter().partition(|c| {
                    let mut read = HashSet::new();
                    joins_two(&with_calls_named(c))
                        || (same_each_time(c)
                            && expression_variables(c, &mut read)
                            && read.is_subset(&own))
                });
                let (right, expression) = match self.beside(&left, &right, tests) {
                    Some((pairs, _)) => (pairs, all_of(rest)),
                    None => (self.walk(*right), expression),
                };
                G::LeftJoin {
                    left: b(self.walk(*left)),
                    right: b(right),
                    expression: expression.map(|e| self.walk_exists(e)),
                }
            }
            G::Lateral { left, right } => {
                let left = self.walk(*left);
                self.lateral += 1;
                let right = self.walk(*right);
                self.lateral -= 1;
                G::Lateral {
                    left: b(left),
                    right: b(right),
                }
            }
            G::Union { left, right } => G::Union {
                left: b(self.walk(*left)),
                right: b(self.walk(*right)),
            },
            G::Minus { left, right } => G::Minus {
                left: b(self.walk(*left)),
                right: b(self.walk(*right)),
            },
            G::Graph { name, inner } => {
                self.scoped += 1;
                self.graphs.push(name.clone());
                let inner = self.walk(*inner);
                self.graphs.pop();
                self.scoped -= 1;
                G::Graph {
                    name,
                    inner: b(inner),
                }
            }
            G::Extend {
                inner,
                variable,
                expression,
            } => G::Extend {
                inner: b(self.walk(*inner)),
                variable,
                expression: self.walk_exists(expression),
            },
            G::OrderBy { inner, expression } => G::OrderBy {
                inner: b(self.walk(*inner)),
                expression,
            },
            G::Project { inner, variables } => G::Project {
                inner: b(self.walk(*inner)),
                variables,
            },
            G::Distinct { inner } => G::Distinct {
                inner: b(self.walk(*inner)),
            },
            G::Reduced { inner } => G::Reduced {
                inner: b(self.walk(*inner)),
            },
            G::Slice {
                inner,
                start,
                length,
            } => G::Slice {
                inner: b(self.walk(*inner)),
                start,
                length,
            },
            G::Group {
                inner,
                variables,
                aggregates,
            } => G::Group {
                inner: b(self.walk(*inner)),
                variables,
                aggregates,
            },
            // TripleTrail's own services evaluate their sub-selects on this store: those are
            // rewritten as the main query is (#857). Their own triples are left as they are.
            G::Service {
                name: NamedNodePattern::NamedNode(name),
                inner,
                silent,
            } if BUILT_IN_SERVICES.contains(&name.as_str()) => G::Service {
                inner: b(self.sub_selects(*inner)),
                name: NamedNodePattern::NamedNode(name),
                silent,
            },
            // Other SERVICE blocks are handed to their handler untouched; paths and VALUES
            // have no FILTER inside.
            other => other,
        }
    }

    /// The sub-selects in a built-in service's pattern, rewritten; the rest as it is.
    fn sub_selects(&mut self, p: GraphPattern) -> GraphPattern {
        use GraphPattern as G;
        match p {
            G::Join { left, right } => G::Join {
                left: Box::new(self.sub_selects(*left)),
                right: Box::new(self.sub_selects(*right)),
            },
            G::Project { .. }
            | G::Slice { .. }
            | G::Distinct { .. }
            | G::Reduced { .. }
            | G::OrderBy { .. } => self.walk(p),
            other => other,
        }
    }
}

/// Whether `t` has a blank node (which a BGP does not project: two of its rows may differ in
/// it alone).
fn has_blank_node(t: &TriplePattern) -> bool {
    matches!(t.subject, TermPattern::BlankNode(_)) || matches!(t.object, TermPattern::BlankNode(_))
}

/// Whether VALUES `rows` are pairwise distinct and bind every variable: joined to other
/// patterns under a DISTINCT, each still gives its own rows.
fn distinct_bound_rows(rows: &[Vec<Option<GroundTerm>>]) -> bool {
    let mut seen = HashSet::new();
    rows.iter()
        .all(|r| r.iter().all(Option::is_some) && seen.insert(r))
}

/// Whether `p`'s join operands hold a GeoSPARQL relation triple.
fn has_relation(p: &GraphPattern) -> bool {
    has_triple(p, is_relation)
}

/// Whether `p`'s join operands hold a triple that is `wanted`.
pub(crate) fn has_triple(p: &GraphPattern, wanted: fn(&TriplePattern) -> bool) -> bool {
    match p {
        GraphPattern::Join { left, right } => has_triple(left, wanted) || has_triple(right, wanted),
        GraphPattern::Bgp { patterns } => patterns.iter().any(wanted),
        _ => false,
    }
}

/// Whether the value of `t` is computed from a geometry when the data has none.
pub(crate) fn is_virtual(t: &TriplePattern) -> bool {
    virtual_function(t).is_some()
}

/// Whether `t` has a triple term, which may hold a blank node of its own.
fn has_triple_term(t: &TriplePattern) -> bool {
    matches!(t.subject, TermPattern::Triple(_)) || matches!(t.object, TermPattern::Triple(_))
}

/// Whether `t` is a GeoSPARQL relation triple.
pub(crate) fn is_relation(t: &TriplePattern) -> bool {
    match &t.predicate {
        NamedNodePattern::NamedNode(p) => p
            .as_str()
            .strip_prefix(GEO)
            .is_some_and(|n| RELATIONS.contains(&n) || NOT_INDEXABLE.contains(&n)),
        NamedNodePattern::Variable(_) => false,
    }
}

/// The join `p` with the blank nodes that link a property path to its siblings written as
/// variables (#48 follow-up). The parser joins `?x (a|b)/geo:hasGeometry ?g` as a path to a
/// blank node and a triple from it; a rewritten BGP projects its variables only, so a blank
/// node would no longer link the two. The variables' names start with `__tt_path_`; a
/// `SELECT` projects its own variables, so they are not returned.
fn linked_through_paths(p: GraphPattern) -> GraphPattern {
    fn ends(p: &GraphPattern, out: &mut HashSet<String>) {
        match p {
            GraphPattern::Join { left, right } => {
                ends(left, out);
                ends(right, out);
            }
            GraphPattern::Path {
                subject, object, ..
            } => {
                for t in [subject, object] {
                    if let TermPattern::BlankNode(b) = t {
                        out.insert(b.as_str().to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    fn term(t: TermPattern, linked: &HashSet<String>) -> TermPattern {
        match t {
            TermPattern::BlankNode(b) if linked.contains(b.as_str()) => {
                Variable::new_unchecked(format!("__tt_path_{}", b.as_str())).into()
            }
            other => other,
        }
    }
    fn rename(p: GraphPattern, linked: &HashSet<String>) -> GraphPattern {
        match p {
            GraphPattern::Join { left, right } => GraphPattern::Join {
                left: Box::new(rename(*left, linked)),
                right: Box::new(rename(*right, linked)),
            },
            GraphPattern::Path {
                subject,
                path,
                object,
            } => GraphPattern::Path {
                subject: term(subject, linked),
                path,
                object: term(object, linked),
            },
            GraphPattern::Bgp { patterns } => GraphPattern::Bgp {
                patterns: patterns
                    .into_iter()
                    .map(|t| TriplePattern {
                        subject: term(t.subject, linked),
                        predicate: t.predicate,
                        object: term(t.object, linked),
                    })
                    .collect(),
            },
            other => other,
        }
    }
    let mut linked = HashSet::new();
    ends(&p, &mut linked);
    if linked.is_empty() {
        p
    } else {
        rename(p, &linked)
    }
}

/// The services of TripleTrail's own that read sub-selects from the store (`st:`, window,
/// routing and path search).
pub const BUILT_IN_SERVICES: [&str; 4] = [
    "http://w3id.org/tripletrail/st",
    "http://w3id.org/tripletrail/window",
    "http://w3id.org/tripletrail/pgr",
    "http://w3id.org/tripletrail/path",
];

/// Rewrites the query's spatial parts: GeoSPARQL relation triples become geometry tests, and
/// FILTERs testing store geometries against a constant geometry or against each other get a
/// `VALUES` block of candidates from the index. The FILTERs stay in place, so results do not
/// change. The index is only built if the query has an indexable test.
pub fn rewrite_query(query: Query, ctx: &dyn SpatialContext) -> (Query, RewriteStats) {
    let mut r = Rewriter::new(ctx);
    r.mentions = mentions(&query);
    let walk = |r: &mut Rewriter<'_>, dataset: &Option<spargebra::algebra::QueryDataset>, p| {
        r.scoped = usize::from(dataset.is_some());
        r.from = dataset.as_ref().map(|d| d.default.clone());
        r.walk(if dataset.is_some() {
            p
        } else {
            joins_out_of_graphs(p)
        })
    };
    let query = match query {
        Query::Select {
            dataset,
            pattern,
            base_iri,
        } => Query::Select {
            pattern: walk(&mut r, &dataset, pattern),
            dataset,
            base_iri,
        },
        Query::Construct {
            template,
            dataset,
            pattern,
            base_iri,
        } => Query::Construct {
            template,
            pattern: walk(&mut r, &dataset, pattern),
            dataset,
            base_iri,
        },
        Query::Describe {
            dataset,
            pattern,
            base_iri,
        } => Query::Describe {
            pattern: walk(&mut r, &dataset, pattern),
            dataset,
            base_iri,
        },
        Query::Ask {
            dataset,
            pattern,
            base_iri,
        } => Query::Ask {
            pattern: walk(&mut r, &dataset, pattern),
            dataset,
            base_iri,
        },
    };
    (query, r.finish())
}

/// [`rewrite_query`] for the `WHERE` of a SPARQL update's `DELETE`/`INSERT` operations.
///
/// The index reflects the store before the update runs, so only the first operation is
/// rewritten: a later one may read what an earlier one of the same request wrote.
pub fn rewrite_update(
    update: spargebra::Update,
    ctx: &dyn SpatialContext,
) -> (spargebra::Update, RewriteStats) {
    use spargebra::GraphUpdateOperation;
    let mut r = Rewriter::new(ctx);
    let operations = update
        .operations
        .into_iter()
        .enumerate()
        .map(|(i, op)| match op {
            GraphUpdateOperation::DeleteInsert {
                delete,
                insert,
                using,
                pattern,
            } if i == 0 => {
                r.scoped = usize::from(using.is_some());
                r.from = using.as_ref().map(|d| d.default.clone());
                let pattern = if using.is_some() {
                    *pattern
                } else {
                    joins_out_of_graphs(*pattern)
                };
                GraphUpdateOperation::DeleteInsert {
                    pattern: Box::new(r.walk(pattern)),
                    delete,
                    insert,
                    using,
                }
            }
            other => other,
        })
        .collect();
    (
        spargebra::Update {
            operations,
            base_iri: update.base_iri,
        },
        r.finish(),
    )
}

/// A query asking for the geometries nearest to a constant geometry:
/// `ORDER BY geof:distance(?w, C) LIMIT k` (or `st:ST_Distance`, `st:ST_DistanceSphere`, or a
/// variable bound to one of those). PostGIS answers this shape with its `<->` index scan.
///
/// The evaluator would compute the distance to every geometry and sort. Instead,
/// [`Knn::bounded`] restricts `?w` to the geometries within `r` (found through the index, in
/// every coordinate space whose geometries a `geof:` distance transforms to, #525), plus every
/// geometry whose distance is an error (invalid, or in a CRS that does not transform), because
/// SPARQL sorts errors first. Once the bounded query returns `k` rows they are exactly the
/// first `k` rows of the original query, since every row it left out has a distance above `r`
/// and sorts after them. Otherwise the caller retries with a larger `r`.
///
/// An `st:` distance refuses geometries in another CRS than the constant, as PostGIS does.
/// Those are left out rather than sorted first, where they would push the nearest geometries
/// out of every answer on a dataset that mixes CRSs (#520); the server logs how many.
#[derive(Debug, Clone)]
pub struct Knn {
    limit: usize,
    distance: Expression,
    var: Variable,
    constant: Term,
    /// The pattern under the `ORDER BY`, which binds `var`.
    pattern: GraphPattern,
}

/// A bounded nearest-neighbour query.
pub struct Bounded {
    pub query: Query,
    /// The radius took in every geometry, so the bounded query is the original one.
    pub complete: bool,
    pub stats: RewriteStats,
}

impl Knn {
    /// The `LIMIT`: the bounded query is exact once it returns this many rows.
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// A radius to start from: the distance that takes in about `4 * limit` indexed
    /// geometries around the constant, whatever the rest of the pattern selects. `None` if
    /// the index cannot tell.
    pub fn first_radius(&self, ctx: &dyn SpatialContext) -> Option<f64> {
        let one = Expression::Literal(spargebra::term::Literal::new_typed_literal(
            "1",
            oxigraph::model::vocab::xsd::DOUBLE,
        ));
        let plan = distance_plan(&self.distance, &one, Cmp::LessOrEqual)?;
        let geom = parse_wkt_literal(&self.constant)?;
        let rect = geom.geometry.bounding_rect()?;
        let index = ctx.index()?;
        let centre = [rect.center().x, rect.center().y];
        let half = rect.width().hypot(rect.height()) / 2.0;
        let n = 4 * self.limit;
        // Degrees to metres at the scale of a degree of latitude: never less than the true
        // distance, so the radius takes in at least those geometries.
        let metres_per_unit = |crs: &Crs| {
            if crs.is_geographic() {
                METRES_PER_DEGREE * 1.02
            } else {
                tripletrail_geo::metres_per_unit(crs).unwrap_or(1.0)
            }
        };
        // In the constant's units, or in metres for a distance in metres.
        let in_units = |d: f64, unit: f64| match plan.margin {
            Margin::Metres(_) => d * unit,
            _ => d * unit / metres_per_unit(&geom.crs),
        };
        // A geometry of a CRS without frame boxes: its own tree.
        if let Crs::Other(iri) = &geom.crs
            && let Some(d) = index.nth_nearest_in_own(iri, centre, n)
        {
            return Some(in_units(d + half, metres_per_unit(&geom.crs)).max(1e-9));
        }
        // The frame (#669): the constant's centre in lon/lat, and the geometries of its CRS,
        // or of any for a test across CRSs (#525).
        let point = if geom.crs.is_geographic() {
            centre
        } else {
            let p = geo::Geometry::Point(geo::Point::new(centre[0], centre[1]));
            let geo::Geometry::Point(p) = tripletrail_geo::transform(&p, &geom.crs, &Crs::Crs84)?
            else {
                return None;
            };
            [p.x(), p.y()]
        };
        let only = (!plan.crosses_crs()).then_some(&geom.crs);
        let degrees = index.nth_nearest_in_frame(only, point, n)?;
        let d = in_units(degrees, METRES_PER_DEGREE * 1.02)
            + in_units(half, metres_per_unit(&geom.crs));
        Some(d.max(1e-9))
    }

    /// The radius for the next round, after one with `radius` returned `rows` rows (fewer
    /// than the limit): grown by the shortfall, since the rows grow with the area.
    pub fn next_radius(&self, radius: f64, rows: usize) -> f64 {
        let rows = (rows as f64).max(0.5);
        radius * ((self.limit as f64 / rows).sqrt() * 1.3).clamp(1.5, 16.0)
    }

    /// `query` with `?w` restricted to the geometries within `radius` of the constant, plus
    /// those whose distance is an error. `None` if the index cannot answer it.
    pub fn bounded(&self, query: &Query, radius: f64, ctx: &dyn SpatialContext) -> Option<Bounded> {
        let start = Instant::now();
        let bound = Expression::Literal(spargebra::term::Literal::new_typed_literal(
            radius.to_string(),
            oxigraph::model::vocab::xsd::DOUBLE,
        ));
        let mut plan = distance_plan(&self.distance, &bound, Cmp::LessOrEqual)?;
        let limits = limits_of(ctx);
        plan.keep_to(&limits);
        let geom = parse_wkt_literal(&self.constant)?;
        let index = ctx.index()?;
        // Every value of the variable must be in the index or have an error distance there.
        let bound_by_indexed = |p: &NamedNodePattern| match p {
            NamedNodePattern::NamedNode(p) if p.as_str() == AS_WKT => index.has_every_wkt_value(),
            NamedNodePattern::NamedNode(p) => {
                index.predicates().covers(p.as_str())
                    && ctx.non_geometry_objects(p.as_str()) == Some(0)
            }
            NamedNodePattern::Variable(_) => false,
        };
        if !binds_through(&self.pattern, &self.var, &bound_by_indexed, false) {
            return None;
        }
        let rect = geom.geometry.bounding_rect()?;
        let bbox = [rect.min().x, rect.min().y, rect.max().x, rect.max().y];
        // The literals the index could not read (invalid, empty): their distance is an error.
        let mut values: Vec<Literal> = index.unreadable().to_vec();
        let (mut found, mut searched, mut other_crs) = (0usize, 0usize, 0usize);
        for (crs, n) in index.spaces() {
            let reach = searches(&index, &plan, &geom.crs, bbox, Some(&crs));
            // The distances to a CRS's geometries are all numbers or all errors (they depend
            // on the two CRSs and the unit), so one geometry tells which.
            let computes = (!reach.is_empty()).then_some(reach).filter(|_| {
                index
                    .entries_in(&crs)
                    .next()
                    .is_some_and(|e| plan.value_one(index.geom(e)).is_some())
            });
            match computes {
                Some(reach) => {
                    searched += n;
                    for e in reach.iter().flat_map(|search| index.candidates(search)) {
                        if plan.accepts_one(index.geom(e)) {
                            values.push(index.literal(e).clone());
                            found += 1;
                        }
                    }
                }
                // As the evaluator has them: errors sort first.
                None if plan.geof => {
                    values.extend(index.entries_in(&crs).map(|e| index.literal(e).clone()));
                }
                // `st:` distances refuse other CRSs, as PostGIS does; sorted first, those
                // errors would push the nearest geometries out of every answer (#520).
                None => other_crs += n,
            }
        }
        // The evaluator says why.
        if limits.over_memory() {
            return None;
        }
        let stats = RewriteStats {
            filters: 1,
            candidates: found,
            lookup: start.elapsed(),
            other_crs,
            ..RewriteStats::default()
        };
        let block = GraphPattern::Values {
            variables: vec![self.var.clone()],
            bindings: values
                .into_iter()
                .map(|l| vec![Some(GroundTerm::Literal(l))])
                .collect(),
        };
        // Rows whose distance is an error stay: they sort first.
        let keep = Expression::Coalesce(vec![
            Expression::LessOrEqual(Box::new(self.distance.clone()), Box::new(bound)),
            Expression::Literal(spargebra::term::Literal::new_typed_literal(
                "true",
                oxigraph::model::vocab::xsd::BOOLEAN,
            )),
        ]);
        fn add(p: &GraphPattern, block: &GraphPattern, keep: &Expression) -> GraphPattern {
            let rec = |inner: &GraphPattern| Box::new(add(inner, block, keep));
            match p {
                GraphPattern::Slice {
                    inner,
                    start,
                    length,
                } => GraphPattern::Slice {
                    inner: rec(inner),
                    start: *start,
                    length: *length,
                },
                GraphPattern::Distinct { inner } => GraphPattern::Distinct { inner: rec(inner) },
                GraphPattern::Reduced { inner } => GraphPattern::Reduced { inner: rec(inner) },
                GraphPattern::Project { inner, variables } => GraphPattern::Project {
                    inner: rec(inner),
                    variables: variables.clone(),
                },
                GraphPattern::OrderBy { inner, expression } => GraphPattern::OrderBy {
                    inner: Box::new(GraphPattern::Filter {
                        expr: keep.clone(),
                        inner: Box::new(join_after(vec![block.clone()], (**inner).clone())),
                    }),
                    expression: expression.clone(),
                },
                other => other.clone(),
            }
        }
        let Query::Select {
            dataset,
            pattern,
            base_iri,
        } = query
        else {
            return None;
        };
        Some(Bounded {
            query: Query::Select {
                dataset: dataset.clone(),
                pattern: add(pattern, &block, &keep),
                base_iri: base_iri.clone(),
            },
            complete: found >= searched,
            stats,
        })
    }
}

/// The nearest-neighbour shape of `query`, if it has one.
pub fn knn(query: &Query) -> Option<Knn> {
    let Query::Select {
        pattern, dataset, ..
    } = query
    else {
        return None;
    };
    if dataset.is_some() {
        return None;
    }
    let GraphPattern::Slice {
        inner,
        length: Some(length),
        ..
    } = pattern
    else {
        return None;
    };
    let mut p = &**inner;
    loop {
        p = match p {
            GraphPattern::Distinct { inner }
            | GraphPattern::Reduced { inner }
            | GraphPattern::Project { inner, .. } => inner,
            _ => break,
        };
    }
    let GraphPattern::OrderBy { inner, expression } = p else {
        return None;
    };
    let Some(spargebra::algebra::OrderExpression::Asc(first)) = expression.first() else {
        return None;
    };
    // `ORDER BY ?d` with `?d` bound to the distance by BIND or a SELECT expression.
    let distance = match first {
        Expression::Variable(v) => {
            let mut q = &**inner;
            loop {
                match q {
                    GraphPattern::Extend {
                        variable,
                        expression,
                        ..
                    } if variable == v => break expression.clone(),
                    GraphPattern::Extend { inner, .. } | GraphPattern::Filter { inner, .. } => {
                        q = inner
                    }
                    _ => return None,
                }
            }
        }
        e => e.clone(),
    };
    let one = Expression::Literal(spargebra::term::Literal::new_typed_literal(
        "1",
        oxigraph::model::vocab::xsd::DOUBLE,
    ));
    match distance_plan(&distance, &one, Cmp::LessOrEqual)?.shape()? {
        // Which predicates may bind it is checked with the index, in `Knn::bounded`.
        Shape::Constant { var, constant }
            if binds_through(
                inner,
                &var,
                &|p| matches!(p, NamedNodePattern::NamedNode(_)),
                false,
            ) =>
        {
            Some(Knn {
                limit: *length,
                distance,
                var,
                constant,
                pattern: (**inner).clone(),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block of pairs is written only when it is within the query memory: with a large
    /// geometry once when a copy for each pair is not, and not at all when that is past it too.
    #[test]
    fn a_block_of_pairs_is_within_the_query_memory() {
        let zone = Literal::new_simple_literal("z".repeat(10_000));
        let points: Vec<Literal> = (0..100).map(Literal::from).collect();
        let pairs: Vec<(&Literal, &Literal)> = points.iter().map(|p| (p, &zone)).collect();
        let (a, b) = (Variable::new_unchecked("a"), Variable::new_unchecked("b"));
        let block = |budget| pairs_pattern((&a, &b), &pairs, budget);
        assert!(matches!(
            block(None),
            Some(GraphPattern::Values { bindings, .. }) if bindings.len() == 100
        ));
        // A megabyte flat, some 20 kB with the zone once.
        let Some(GraphPattern::Join { left, right }) = block(Some(VALUES_COPIES * 100_000)) else {
            panic!("not written once for the zone")
        };
        let rows = |p: &GraphPattern| match p {
            GraphPattern::Values { bindings, .. } => bindings.len(),
            p => panic!("{p:?}"),
        };
        assert_eq!((rows(&left), rows(&right)), (1, 100));
        assert!(block(Some(VALUES_COPIES * 10_000)).is_none());
    }

    /// A join with more candidates than it may hold splits its probes and gives the pairs of
    /// one that holds them all, without testing pairs as the sweep finds them (#340). Only
    /// a cap below one probe's candidates falls back to that.
    #[test]
    fn a_join_over_its_candidate_cap_splits_its_probes() {
        use geo::Intersects;
        let wkt = |w: String| {
            let l = Literal::new_typed_literal(
                w,
                oxigraph::model::NamedNode::new_unchecked(
                    "http://www.opengis.net/ont/geosparql#wktLiteral",
                ),
            );
            parse_wkt_literal(&Term::Literal(l)).expect("valid WKT")
        };
        // 40 short lines across a 30 x 30 grid of unit squares, 0.1 apart.
        let mut geoms: Vec<Arc<Geom>> = Vec::new();
        for k in 0..40 {
            let (x, y) = (k as f64 * 0.7, (k * 7 % 29) as f64 + 0.5);
            geoms.push(wkt(format!("LINESTRING({x} {y}, {} {})", x + 2.0, y + 0.3)));
        }
        for i in 0..30 {
            for j in 0..30 {
                let (x, y) = (i as f64 * 1.1, j as f64 * 1.1);
                geoms.push(wkt(format!(
                    "POLYGON(({x} {y}, {} {y}, {} {}, {x} {}, {x} {y}))",
                    x + 1.0,
                    x + 1.0,
                    y + 1.0,
                    y + 1.0
                )));
            }
        }
        let sides: Vec<SideGeometry> = geoms
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let r = g.geometry.bounding_rect().expect("not empty");
                SideGeometry {
                    id: TermId(i as u64),
                    crs: g.crs.clone(),
                    bbox: [r.min().x, r.min().y, r.max().x, r.max().y],
                    frame: None,
                }
            })
            .collect();
        let lazy = |range: std::ops::Range<usize>| -> Vec<Lazy<'_>> {
            range
                .enumerate()
                .map(|(at, i)| Lazy {
                    at: at as u32,
                    geometry: &sides[i],
                    parsed: std::sync::OnceLock::new(),
                })
                .collect()
        };
        let load = |id: TermId| Some(geoms[id.0 as usize].clone());
        let test = |a: &Geom, b: &Geom| a.geometry.intersects(&b.geometry);
        let value = |a: &Geom, b: &Geom| test(a, b).then_some(1.0);
        let cancelled = || false;
        let room = PairRoom::new(usize::MAX);
        let refine = Refine {
            load_probe: &load,
            read_other: &load,
            test: &value,
            cancelled: &cancelled,
            started: Instant::now(),
            room: &room,
        };
        let expected: Vec<(u32, u32)> = (0..40)
            .flat_map(|p| (40..geoms.len()).map(move |o| (p, o)))
            .filter(|&(p, o)| test(&geoms[p], &geoms[o]))
            .map(|(p, o)| (p as u32, (o - 40) as u32))
            .collect();
        assert!(expected.len() > 100, "{} pairs", expected.len());
        let fallback = std::sync::atomic::AtomicUsize::new(0);
        let accepts = |p: &Lazy<'_>, o: &Lazy<'_>| {
            fallback.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            match (p.geom(&load), o.geom(&load)) {
                (Some(a), Some(b)) => test(a, b),
                _ => false,
            }
        };
        // Every line meets at most a dozen squares' boxes: a cap of 16 splits the 40 lines
        // down to a few at a time, and a cap of 1 leaves single lines over it.
        for (cap, falls_back) in [(usize::MAX, false), (16, false), (1, true)] {
            for threads in [1, 4] {
                fallback.store(0, std::sync::atomic::Ordering::Relaxed);
                let (probe, other) = (lazy(0..40), lazy(40..geoms.len()));
                let found = sweep_lazy(
                    Margin::None,
                    false,
                    &probe,
                    &other,
                    threads,
                    &accepts,
                    &refine,
                    cap,
                );
                let found: Option<Vec<(u32, u32)>> =
                    found.map(|f| f.into_iter().map(|(p, o, _)| (p, o)).collect());
                assert_eq!(
                    found.as_deref(),
                    Some(&expected[..]),
                    "cap {cap}, {threads} threads"
                );
                let used = fallback.load(std::sync::atomic::Ordering::Relaxed) > 0;
                assert_eq!(used, falls_back, "cap {cap}, {threads} threads");
                // With room for fewer pairs than there are, it stops; for just as many, not.
                for (limit, stops) in [(expected.len() - 1, true), (expected.len(), false)] {
                    let room = PairRoom::new(limit);
                    let refine = Refine {
                        room: &room,
                        ..refine
                    };
                    let found = sweep_lazy(
                        Margin::None,
                        false,
                        &probe,
                        &other,
                        threads,
                        &accepts,
                        &refine,
                        cap,
                    );
                    assert_eq!(found.is_none(), stops, "cap {cap}, room {limit}");
                    assert_eq!(room.is_past(), stops, "cap {cap}, room {limit}");
                }
            }
        }
    }

    #[test]
    fn a_line_reaches_a_box_only_near_its_segments() {
        let crs = Crs::Other("http://example.org/plane".to_owned());
        // An L-shaped line whose box covers (0, 0) to (10, 10).
        let line: geo::Geometry<f64> =
            geo::LineString::from(vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]).into();
        let inside_corner: sweep::Bbox = ([1.0, 8.0], [2.0, 9.0]);
        let on_segment: sweep::Bbox = ([4.0, -1.0], [5.0, 1.0]);
        assert!(!reaches(Margin::None, &crs, &line, &inside_corner));
        assert!(reaches(Margin::None, &crs, &line, &on_segment));
        // Within the margin of the vertical segment.
        let near: sweep::Bbox = ([8.5, 4.0], [9.0, 5.0]);
        assert!(!reaches(Margin::None, &crs, &line, &near));
        assert!(reaches(Margin::Planar(1.0), &crs, &line, &near));
        // Points and one-point lines.
        let point: geo::Geometry<f64> = geo::Point::new(1.5, 8.5).into();
        assert!(reaches(Margin::None, &crs, &point, &inside_corner));
        let one: geo::Geometry<f64> = geo::LineString::from(vec![(1.5, 8.5)]).into();
        assert!(reaches(Margin::None, &crs, &one, &inside_corner));
        // A polygon may meet the box anywhere inside: kept.
        let square: geo::Geometry<f64> =
            geo::Rect::new((0.0, 0.0), (10.0, 10.0)).to_polygon().into();
        assert!(reaches(Margin::None, &crs, &square, &inside_corner));
        let collection =
            geo::Geometry::GeometryCollection(geo::GeometryCollection::from(vec![line, square]));
        assert!(reaches(Margin::None, &crs, &collection, &inside_corner));
    }

    #[test]
    fn variable_mentions_skip_iris_and_strings() {
        let q = spargebra::SparqlParser::new()
            .parse_query(
                "SELECT ?w1 WHERE { ?s <http://x/?w2> ?w1 . ?s <http://x/p> ?w2 . \
             FILTER(?w1 < ?w2 && ?w10 <= 3 && STR(?w2) != \"?w1 \\\" ?w2\") }",
            )
            .unwrap();
        let m = mentions(&q);
        assert_eq!(m.get("w1"), Some(&3), "{q}");
        assert_eq!(m.get("w2"), Some(&3), "{q}");
        assert_eq!(m.get("w10"), Some(&1), "{q}");
    }

    /// The (?a ?b) solutions of a pattern made of VALUES, joins and unions.
    fn solutions(p: &GraphPattern) -> HashSet<(String, String)> {
        fn rows(p: &GraphPattern) -> Vec<HashMap<String, String>> {
            match p {
                GraphPattern::Values {
                    variables,
                    bindings,
                } => bindings
                    .iter()
                    .map(|row| {
                        variables
                            .iter()
                            .zip(row)
                            .map(|(v, t)| match t {
                                Some(GroundTerm::Literal(l)) => {
                                    (v.as_str().to_owned(), l.value()[..1].to_owned())
                                }
                                _ => unreachable!(),
                            })
                            .collect()
                    })
                    .collect(),
                GraphPattern::Join { left, right } => {
                    let mut out = Vec::new();
                    for l in rows(left) {
                        for r in rows(right) {
                            let mut m = l.clone();
                            m.extend(r);
                            out.push(m);
                        }
                    }
                    out
                }
                GraphPattern::Union { left, right } => {
                    let mut out = rows(left);
                    out.extend(rows(right));
                    out
                }
                _ => unreachable!(),
            }
        }
        rows(p)
            .into_iter()
            .map(|m| (m["a"].clone(), m["b"].clone()))
            .collect()
    }

    #[test]
    fn pairs_of_large_geometries_are_written_once_per_geometry() {
        // Three 2 MB "polygons" (named by their first letter), each with 40 small "lines".
        let polygons: Vec<Literal> = ["x", "y", "z"]
            .iter()
            .map(|n| Literal::new_simple_literal(format!("{n}{}", " ".repeat(2 << 20))))
            .collect();
        let lines: Vec<Literal> = (0..40)
            .map(|i| Literal::new_simple_literal(format!("{}", (b'a' + i % 26) as char)))
            .collect();
        let pairs: Vec<(&Literal, &Literal)> = polygons
            .iter()
            .flat_map(|p| lines.iter().map(move |l| (l, p)))
            .collect();
        let (a, b) = (Variable::new_unchecked("a"), Variable::new_unchecked("b"));
        let pattern = pairs_pattern((&a, &b), &pairs, None).unwrap();
        // Grouped on the polygons: one VALUES row per polygon, not one per pair.
        let polygon_rows = |p: &GraphPattern| {
            fn count(p: &GraphPattern, var: &Variable) -> usize {
                match p {
                    GraphPattern::Values {
                        variables,
                        bindings,
                    } if variables.contains(var) => bindings.len(),
                    GraphPattern::Join { left, right } | GraphPattern::Union { left, right } => {
                        count(left, var) + count(right, var)
                    }
                    _ => 0,
                }
            }
            count(p, &b)
        };
        assert_eq!(polygon_rows(&pattern), 3);
        let expected: HashSet<(String, String)> = pairs
            .iter()
            .map(|(l, p)| (l.value()[..1].to_owned(), p.value()[..1].to_owned()))
            .collect();
        assert_eq!(solutions(&pattern), expected);
    }

    #[test]
    fn small_pairs_stay_one_values_block() {
        let (x, y) = (
            Literal::new_simple_literal("x"),
            Literal::new_simple_literal("y"),
        );
        let (a, b) = (Variable::new_unchecked("a"), Variable::new_unchecked("b"));
        let pattern = pairs_pattern((&a, &b), &[(&x, &y), (&y, &x)], None).unwrap();
        assert!(
            matches!(&pattern, GraphPattern::Values { bindings, .. } if bindings.len() == 2),
            "{pattern:?}"
        );
    }

    /// A store whose timeout passes while it reads a join side's rows: the rewrite must end
    /// there, not evaluate the sides again for another way of joining (#338). On OSM Europe
    /// those other ways ran on for minutes past the query's timeout.
    #[test]
    fn a_join_cancelled_while_reading_a_side_evaluates_nothing_more() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        #[derive(Default)]
        struct TimesOut {
            cancelled: AtomicBool,
            sides: AtomicUsize,
            evaluated: AtomicUsize,
        }
        impl SpatialContext for TimesOut {
            fn index(&self) -> Option<Arc<SpatialIndex>> {
                self.evaluated.fetch_add(1, Ordering::Relaxed);
                None
            }
            fn indexed_predicates(&self) -> Option<IndexedPredicates> {
                Some(IndexedPredicates::default())
            }
            fn has_predicate(&self, _: &str) -> bool {
                true
            }
            fn values_of(&self, _: &GraphPattern, _: &Variable) -> Option<Vec<Term>> {
                self.evaluated.fetch_add(1, Ordering::Relaxed);
                Some(Vec::new())
            }
            fn rows_of(&self, _: &GraphPattern, _: &[Variable]) -> Option<Vec<Vec<Option<Term>>>> {
                self.evaluated.fetch_add(1, Ordering::Relaxed);
                Some(Vec::new())
            }
            fn side_ids(&self, _: &GraphPattern, _: &Variable) -> Option<IdSide> {
                // The timeout passes while the side is read: the store gives up on it.
                self.sides.fetch_add(1, Ordering::Relaxed);
                self.cancelled.store(true, Ordering::Relaxed);
                None
            }
            fn cancelled(&self) -> bool {
                self.cancelled.load(Ordering::Relaxed)
            }
        }
        let q = spargebra::SparqlParser::new()
            .parse_query(
                "PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
                 PREFIX geof: <http://www.opengis.net/def/function/geosparql/> \
                 SELECT (COUNT(*) AS ?n) WHERE { \
                   ?t a <http://x/Track> ; geo:hasGeometry/geo:asWKT ?w1 . \
                   ?l a <http://x/Landuse> ; geo:hasGeometry/geo:asWKT ?w2 . \
                   FILTER(geof:sfIntersects(?w1, ?w2)) }",
            )
            .unwrap();
        let ctx = TimesOut::default();
        let (_, stats) = rewrite_query(q, &ctx);
        assert_eq!(ctx.sides.load(Ordering::Relaxed), 1);
        assert_eq!(ctx.evaluated.load(Ordering::Relaxed), 0, "{stats:?}");
        assert_eq!(stats.joins, 0);
    }
}
