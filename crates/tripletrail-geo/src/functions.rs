use crate::crs::is_measured_on_the_ground;
use crate::geosparql11::literal_like;
use crate::literal::{Crs, Geom, parse_wkt_literal, wkt_literal};
use crate::simplify::Simplify;
use crate::ticking::ticking;
use crate::vertical::Part;
use geo::algorithm::dimensions::Dimensions;
use geo::line_measures::{Distance, Euclidean, Geodesic, InterpolateLine, Length};
use geo::{
    Area, BoundingRect, Centroid, Closest, ClosestPoint, ConvexHull, Coord, Geometry,
    HasDimensions, LineLocatePoint, LineString, MapCoords, Point,
};
use oxigraph::model::vocab::xsd;
use oxigraph::model::{Literal, NamedNode, Term};
use oxigraph::sparql::SparqlEvaluator;
use spareval::AggregateFunctionAccumulator;
use std::sync::Arc;

/// GeoSPARQL function namespace.
pub const GEOF: &str = "http://www.opengis.net/def/function/geosparql/";
/// Namespace for PostGIS-named functions (`st:ST_LineLocatePoint`, ...).
pub const ST: &str = "http://w3id.org/tripletrail/st#";
const UOM: &str = "http://www.opengis.net/def/uom/OGC/1.0/";

/// A registered function: SPARQL arguments in, value out (`None` is a SPARQL error).
pub type Func = Arc<dyn Fn(&[Term]) -> Option<Term> + Send + Sync>;

pub(crate) fn func(f: impl Fn(&[Term]) -> Option<Term> + Send + Sync + 'static) -> Func {
    Arc::new(f)
}

/// All functions of this crate, by IRI.
pub type FunctionTable = Vec<(NamedNode, Func)>;

static BY_IRI: std::sync::LazyLock<std::collections::HashMap<String, Func>> =
    std::sync::LazyLock::new(|| {
        function_table()
            .into_iter()
            .map(|(n, f)| (n.into_string(), f))
            .collect()
    });

/// Looks a function up by IRI, e.g. to evaluate a predicate outside the SPARQL evaluator.
pub fn function(iri: &str) -> Option<Func> {
    BY_IRI.get(iri).cloned()
}

/// Registers every function of [`function_table`] and every aggregate of
/// [`crate::aggregate_functions`] on the evaluator.
pub fn register(evaluator: SparqlEvaluator) -> SparqlEvaluator {
    register_with_source(evaluator, None)
}

/// [`register`], with the functions reading geometry literals from `source` first (see
/// [`crate::with_geometry_source`]).
pub fn register_with_source(
    evaluator: SparqlEvaluator,
    source: Option<Arc<crate::GeometrySource>>,
) -> SparqlEvaluator {
    register_with(evaluator, source, None)
}

/// The value of a function's call that stops with its query, and holds no more than the query may.
fn limited_call(check: &crate::cancel::Check, f: impl FnOnce() -> Option<Term>) -> Option<Term> {
    use crate::cancel::{Budget, Control};
    let budget = Budget::new(spareval::custom_function_call_memory().min(MOST_HELD));
    let control = Control::new(Arc::clone(check)).with_budget(Arc::clone(&budget));
    let value = crate::limited(control, f).flatten();
    if budget.is_over() {
        spareval::custom_function_call_holds_too_much(MOST_HELD);
        return None;
    }
    value
}

/// An aggregate whose result is made by a [`limited_call`].
struct StoppingAggregate {
    accumulator: Box<dyn AggregateFunctionAccumulator + Send + Sync>,
    check: crate::cancel::Check,
}

impl AggregateFunctionAccumulator for StoppingAggregate {
    fn accumulate(&mut self, element: Term) {
        self.accumulator.accumulate(element);
    }

    fn finish(&mut self) -> Option<Term> {
        limited_call(&self.check, || self.accumulator.finish())
    }

    fn held_bytes(&self) -> usize {
        self.accumulator.held_bytes()
    }
}

/// The bytes one call may hold when its query has no lower limit.
const MOST_HELD: usize = 1 << 30;

/// [`register_with_source`], with the functions stopping once `cancel` says so: a call
/// then has no value, and functions that loop for long (`ST_GeometricMedian`,
/// `ST_GeneratePoints`, ...) end early. The evaluator, with the same token, then fails the
/// query as cancelled.
pub fn register_with(
    mut evaluator: SparqlEvaluator,
    source: Option<Arc<crate::GeometrySource>>,
    cancel: Option<crate::cancel::Check>,
) -> SparqlEvaluator {
    for (name, f) in function_table() {
        let f: Func = match &cancel {
            Some(check) => {
                let check = Arc::clone(check);
                Arc::new(move |args: &[Term]| {
                    if check() {
                        return None;
                    }
                    limited_call(&check, || f(args))
                })
            }
            None => f,
        };
        evaluator = match &source {
            Some(source) => {
                let source = Arc::clone(source);
                evaluator.with_custom_function(name, move |args| {
                    crate::with_geometry_source(&*source, || f(args))
                })
            }
            None => evaluator.with_custom_function(name, move |args| f(args)),
        };
    }
    for (name, make) in crate::geosparql11::aggregate_functions() {
        let cancel = cancel.clone();
        evaluator = evaluator.with_custom_aggregate_function(name, move || match &cancel {
            Some(check) => Box::new(StoppingAggregate {
                accumulator: make(),
                check: Arc::clone(check),
            }),
            None => make(),
        });
    }
    evaluator
}

const EARTH_RADIUS: f64 = 6_371_008.8;

/// The plane a buffer in metres is made in, for a geometry on geographic coordinates: a
/// transverse Mercator projection on the WGS84 ellipsoid, centred on the geometry. It keeps
/// lengths to 0.03 % up to 150 km east and west of its meridian, at any distance north and
/// south (#1797).
struct LocalMercator {
    lon0: f64,
    north: f64,
}

impl LocalMercator {
    /// The degrees of longitude it reaches east and west: beyond, its lengths are a third too
    /// long and more.
    const REACH: f64 = 45.0;

    fn projs() -> Option<&'static (proj4rs::Proj, proj4rs::Proj)> {
        static PROJS: std::sync::OnceLock<Option<(proj4rs::Proj, proj4rs::Proj)>> =
            std::sync::OnceLock::new();
        PROJS
            .get_or_init(|| {
                Some((
                    proj4rs::Proj::from_proj_string("+proj=longlat +ellps=WGS84 +no_defs").ok()?,
                    proj4rs::Proj::from_proj_string(
                        "+proj=etmerc +lat_0=0 +lon_0=0 +ellps=WGS84 +units=m +no_defs",
                    )
                    .ok()?,
                ))
            })
            .as_ref()
    }

    /// Centred on `bounds`; `None` when they are too wide for one projection.
    fn around(bounds: geo::Rect<f64>) -> Option<Self> {
        let c = bounds.center();
        if bounds.width() / 2.0 > Self::REACH {
            return None;
        }
        let mut out = Self {
            lon0: c.x,
            north: 0.0,
        };
        out.north = out.forward(c)?.y;
        Some(out)
    }

    /// Longitudes count from the centre, so one past 180 degrees stays past it.
    fn forward(&self, c: Coord<f64>) -> Option<Coord<f64>> {
        let (geographic, plane) = Self::projs()?;
        let at = ((c.x - self.lon0).to_radians(), c.y.to_radians());
        let (x, y) = crate::crs::proj4(geographic, plane, at);
        (x.is_finite() && y.is_finite()).then_some(Coord {
            x,
            y: y - self.north,
        })
    }

    fn inverse(&self, c: Coord<f64>) -> Option<Coord<f64>> {
        let (geographic, plane) = Self::projs()?;
        let (x, y) = crate::crs::proj4(plane, geographic, (c.x, c.y + self.north));
        (x.is_finite() && y.is_finite()).then(|| Coord {
            x: x.to_degrees() + self.lon0,
            y: y.to_degrees(),
        })
    }
}

/// The parts of a plane buffer. Each part of a widening one holds a circle of radius `r`:
/// smaller ones are slivers that rounding leaves along nearly straight lines.
fn buffer_parts(g: &Geometry<f64>, r: f64) -> geo::MultiPolygon<f64> {
    let mut parts = crate::overlay::buffer(g, r);
    if r > 0.0 {
        parts.0.retain(|p| p.unsigned_area() > r * r);
    }
    parts
}

/// Brings geometries to the plane of a [`LocalMercator`], their edges in pieces where they bend.
struct Bent<'a> {
    plane: &'a LocalMercator,
    /// How far, in metres, a piece may be from where its edge lies.
    bend: f64,
    /// The length of the shortest piece, in degrees.
    shortest: f64,
    /// An edge shorter than this, in degrees, bends less than `bend`.
    straight: f64,
}

impl Bent<'_> {
    fn line(&self, l: &geo::LineString<f64>) -> Option<geo::LineString<f64>> {
        let mut out = Vec::with_capacity(l.0.len());
        let mut last = match l.0.first() {
            Some(c) => self.plane.forward(*c)?,
            None => return Some(geo::LineString(out)),
        };
        out.push(last);
        for s in l.0.windows(2) {
            crate::ticking::tick();
            let (a, along) = (s[0], s[1] - s[0]);
            let to = self.plane.forward(s[1])?;
            // An arc is a quarter less far from its chord half way to an end. The quarters tell
            // of a long edge that bends to one side and then to the other.
            let mut far = 0_f64;
            let quarters = [(0.5, 1.0), (0.25, 4.0 / 3.0), (0.75, 4.0 / 3.0)];
            let length = along.x.hypot(along.y);
            let some = match length {
                l if l < self.straight => 0,
                l if l < 0.1 => 1,
                _ => 3,
            };
            for (t, more) in &quarters[..some] {
                let off = self.plane.forward(a + along * *t)? - (last + (to - last) * *t);
                far = far.max(off.x.hypot(off.y) * more);
            }
            // Pieces of an nth of the length are n² times less far.
            let most = length / self.shortest;
            let pieces = (far / self.bend).sqrt().min(most).ceil();
            for i in 1..pieces as usize {
                out.push(self.plane.forward(a + along * (i as f64 / pieces))?);
            }
            out.push(to);
            last = to;
        }
        Some(geo::LineString(out))
    }

    fn polygon(&self, p: &geo::Polygon<f64>) -> Option<geo::Polygon<f64>> {
        let holes = p.interiors().iter().map(|h| self.line(h));
        Some(geo::Polygon::new(
            self.line(p.exterior())?,
            holes.collect::<Option<_>>()?,
        ))
    }

    fn geometry(&self, g: &Geometry<f64>) -> Option<Geometry<f64>> {
        Some(match g {
            Geometry::LineString(l) => Geometry::LineString(self.line(l)?),
            Geometry::MultiLineString(m) => {
                let lines = m.0.iter().map(|l| self.line(l));
                Geometry::MultiLineString(geo::MultiLineString(lines.collect::<Option<_>>()?))
            }
            Geometry::Polygon(p) => Geometry::Polygon(self.polygon(p)?),
            Geometry::MultiPolygon(m) => {
                let polygons = m.0.iter().map(|p| self.polygon(p));
                Geometry::MultiPolygon(geo::MultiPolygon(polygons.collect::<Option<_>>()?))
            }
            Geometry::GeometryCollection(c) => {
                let members = c.0.iter().map(|g| self.geometry(g));
                Geometry::GeometryCollection(geo::GeometryCollection(
                    members.collect::<Option<_>>()?,
                ))
            }
            other => other
                .try_map_coords(|c| self.plane.forward(c).ok_or(()))
                .ok()?,
        })
    }
}

/// The buffer of `r` metres around a geometry on geographic coordinates (#1797).
fn metre_buffer(g: &Geometry<f64>, r: f64) -> Option<geo::MultiPolygon<f64>> {
    let bounds = g.bounding_rect()?;
    let Some(plane) = LocalMercator::around(bounds) else {
        // Around a good part of the globe: in the plane tangent at its middle.
        let plane = Tangent::at(bounds.center());
        return Some(buffer_parts(&plane.forward(g), r).map_coords(|c| plane.inverse(c)));
    };
    // An edge that is straight in longitude and latitude bends in the projection. Cut into pieces
    // that bend less than 1/1500 of the buffer's width, or a millimetre.
    let bend = (r.abs() / 1500.0).max(1e-3);
    // An edge bends by its length squared over eight times the radius of the bend: at least this.
    let latitude = bounds.min().y.abs().max(bounds.max().y.abs()).min(89.0);
    let curve = latitude.to_radians().tan() + bounds.width().to_radians();
    let flat = Bent {
        plane: &plane,
        bend,
        shortest: densify_step(g, 0.0)?,
        straight: (8.0 * bend / EARTH_RADIUS / curve.max(1e-9))
            .sqrt()
            .to_degrees(),
    }
    .geometry(g)?;
    buffer_parts(&flat, r)
        .try_map_coords(|c| plane.inverse(c).ok_or(()))
        .ok()
}

/// A polygon for one part, as PostGIS and GEOS give, else all the parts.
fn one_or_more(mut parts: geo::MultiPolygon<f64>) -> Geometry<f64> {
    match parts.0.len() {
        1 => Geometry::Polygon(parts.0.remove(0)),
        _ => Geometry::MultiPolygon(parts),
    }
}

pub(crate) fn geom(t: &Term) -> Option<Arc<Geom>> {
    parse_wkt_literal(t)
}

pub(crate) fn num(t: &Term) -> Option<f64> {
    let Term::Literal(l) = t else { return None };
    let dt = l.datatype();
    if dt == xsd::DOUBLE
        || dt == xsd::DECIMAL
        || dt == xsd::INTEGER
        || dt == xsd::FLOAT
        || dt.as_str().starts_with("http://www.w3.org/2001/XMLSchema#")
            && l.value().parse::<f64>().is_ok()
    {
        l.value().parse().ok()
    } else {
        None
    }
}

pub(crate) fn double(v: f64) -> Option<Term> {
    v.is_finite().then(|| Literal::from(v).into())
}

pub(crate) fn boolean(v: bool) -> Option<Term> {
    Some(Literal::from(v).into())
}

pub(crate) fn integer(v: i64) -> Option<Term> {
    Some(Literal::from(v).into())
}

/// Two geometries comparable in one coordinate space.
pub(crate) fn same_space(a: &Geom, b: &Geom) -> bool {
    a.crs == b.crs || (a.crs.is_geographic() && b.crs.is_geographic())
}

/// [`same_space`], for a function that gives no value otherwise: the query running on this
/// thread is told (#1763).
pub(crate) fn one_space(a: &Geom, b: &Geom) -> bool {
    let same = same_space(a, b);
    if !same {
        crate::mixed::refused(&a.crs, &b.crs);
    }
    same
}

thread_local! {
    /// Whether GeoSPARQL functions refuse geometries in different CRSs on this thread, as
    /// before #525 ([`with_strict_crs`]).
    static STRICT_CRS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with the GeoSPARQL functions (`geof:`) on two geometries in different CRSs an
/// error, as the PostGIS-style ones (`st:`) always are, instead of computing in the first
/// one's CRS (#525), or not, on this thread; then puts back the setting before. An engine
/// runs each query in its own setting (`Engine::with_strict_crs`, #564); a query that
/// spreads its work over helper threads gives them the setting with this.
pub fn with_strict_crs<R>(strict: bool, f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            STRICT_CRS.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(STRICT_CRS.with(|c| c.replace(strict)));
    f()
}

/// Whether the query running on this thread refuses geometries in different CRSs
/// ([`with_strict_crs`]); off outside a query.
pub fn strict_crs() -> bool {
    STRICT_CRS.with(std::cell::Cell::get)
}

/// `b` in the coordinate space of `a`, for a GeoSPARQL function of both: itself when they
/// share one, otherwise transformed into the CRS of `a`, as GeoSPARQL 1.1 computes a function
/// of two geometries "in the spatial reference system of geom1" (#525). `None`, an error, when
/// either CRS has no transformation here or [`strict_crs`] is on.
pub(crate) fn aligned<'b>(a: &Geom, b: &'b Geom) -> Option<Aligned<'b>> {
    if same_space(a, b) {
        return Some(Aligned::Same(b));
    }
    if strict_crs() {
        crate::mixed::refused(&a.crs, &b.crs);
        return None;
    }
    if b.crs.is_geographic() && !a.crs.is_geographic() && b.surface.is_none() {
        // Edges of longitude and latitude bend in a projected CRS: a box's lower edge (a
        // parallel) is an arc in Lambert 72, and its two corners alone leave out the features
        // along it (#521). Densified first, to a hundredth of a degree (about a kilometre,
        // whose chord is within millimetres of the arc), and kept: `b` is most often a
        // query's constant, tested against every candidate.
        return moved(b, &a.crs, true).map(Aligned::Shared);
    }
    use geo::CoordsIter;
    if b.geometry.coords_count() >= MOVED_WORTH && b.surface.is_none() {
        return moved(b, &a.crs, false).map(Aligned::Shared);
    }
    // A few points are transformed faster than kept.
    if geo::CoordsIter::coords_count(&b.geometry) < KEPT_FROM {
        return crate::crs::transform_geom(b, &a.crs).map(Aligned::Moved);
    }
    b.moved(&a.crs, || crate::crs::transform_geom(b, &a.crs))
        .map(Aligned::Shared)
}

/// From how many coordinates [`aligned`] keeps a geometry it transformed.
const KEPT_FROM: usize = 16;

/// A geometry as [`aligned`] gives it: the second one itself, or moved into the first's CRS.
pub(crate) enum Aligned<'b> {
    Same(&'b Geom),
    Moved(Geom),
    Shared(Arc<Geom>),
}

impl std::ops::Deref for Aligned<'_> {
    type Target = Geom;

    fn deref(&self) -> &Geom {
        match self {
            Aligned::Same(g) => g,
            Aligned::Moved(g) => g,
            Aligned::Shared(g) => g,
        }
    }
}

/// The longest edge, in degrees, of a geographic geometry transformed into a projected CRS
/// to be compared with a geometry there ([`aligned`]); longer for a large geometry
/// ([`densify_step`]).
const DENSIFY_DEGREES: f64 = 0.01;
const DENSIFY_POINTS: f64 = 16_384.0;

/// The most points [`densify_step`] lets a geometry of many edges have.
const DENSIFY_ALL: f64 = 131_072.0;

/// The longest edge to cut `g` into, in its own unit: `step`, or longer for a large geometry,
/// so that its bounds have at most [`DENSIFY_POINTS`] points around them and all its edges at
/// most [`DENSIFY_ALL`]. Edges that lie on each other are cut into fewer pieces still: a
/// relation computes where each piece meets each other one, which took minutes for a line of a
/// hundred points that goes to and fro (#1966). `None` when the length is not a number.
fn densify_step(g: &Geometry<f64>, step: f64) -> Option<f64> {
    let edges = crate::postgis::edges(g);
    let length = crate::postgis::edges_length(&edges);
    let bounds = g.bounding_rect().map_or(0.0, |r| r.width() + r.height());
    length.is_finite().then(|| {
        step.max(2.0 * bounds / DENSIFY_POINTS)
            .max(length.max(shared_length(&edges)) / DENSIFY_ALL)
    })
}

/// The length that each two of `edges` share, over all pairs.
fn shared_length(edges: &[geo::Line<f64>]) -> f64 {
    // The edges on one infinite line, as where they start and end along it.
    let mut lines: std::collections::HashMap<(i64, i64), Vec<(f64, f64)>> = Default::default();
    for e in edges {
        let length = e.dx().hypot(e.dy());
        if length == 0.0 {
            continue;
        }
        let (mut x, mut y) = (e.dx() / length, e.dy() / length);
        if x < 0.0 || (x == 0.0 && y < 0.0) {
            (x, y) = (-x, -y);
        }
        let aside = x * e.start.y - y * e.start.x;
        let along = |c: Coord<f64>| x * c.x + y * c.y;
        let (from, to) = (along(e.start), along(e.end));
        let on = lines
            .entry(((y * 1e6).round() as i64, (aside * 1e6).round() as i64))
            .or_default();
        on.push((from.min(to), 1.0));
        on.push((from.max(to), -1.0));
    }
    let mut shared = 0.0;
    for ends in lines.values_mut().filter(|e| e.len() > 2) {
        ends.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut last, mut depth) = (0.0, 0.0);
        for &(at, change) in ends.iter() {
            if depth > 1.0 {
                shared += (at - last) * depth * (depth - 1.0) / 2.0;
            }
            depth += change;
            last = at;
        }
    }
    shared
}

/// The geometries transformed lately on this thread, by their CRS, geometry and target CRS, and
/// by whether points were added first ([`moved`]).
struct Moved {
    dense: bool,
    from: Crs,
    to: Crs,
    source: geo::Geometry<f64>,
    moved: Arc<Geom>,
}

/// How many [`Moved`] a thread keeps, and the largest source geometry (in coordinates) kept.
/// Comparing a candidate with them costs a look at each of their coordinates, which is much less
/// than to transform those (#2273).
const MOVED_KEPT: usize = 4;
const MOVED_LARGEST: usize = 65_536;
/// A geometry of fewer coordinates is transformed again rather than kept, when no points are
/// added to it.
const MOVED_WORTH: usize = 256;

thread_local! {
    static MOVED: std::cell::RefCell<Vec<Moved>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `b` transformed into `to`; `dense` (for a geographic `b`), with points added to it first. A query's constant (the box of an
/// OGC API `bbox`, of a tile) comes here once for each candidate: it is transformed once on
/// each thread and kept, with its prepared form, for the next calls (#521).
fn moved(b: &Geom, to: &Crs, dense: bool) -> Option<Arc<Geom>> {
    use geo::{BoundingRect, CoordsIter};
    // With heights it is not kept: their transform is noted for each query.
    let keep = b.zm.is_none() && b.geometry.coords_count() <= MOVED_LARGEST;
    if keep {
        let hit = MOVED.with(|m| {
            m.borrow()
                .iter()
                .find(|m| {
                    m.dense == dense && m.from == b.crs && m.to == *to && m.source == b.geometry
                })
                .map(|m| Arc::clone(&m.moved))
        });
        if hit.is_some() {
            return hit;
        }
    }
    // Past the poles or a full turn, a projection gives no curve but points all over
    // the plane, where every edge crosses the others (#1966): no points are added there.
    let on_earth = b.geometry.bounding_rect().is_none_or(|r| {
        r.min().x >= -360.0 && r.max().x <= 360.0 && r.min().y >= -90.0 && r.max().y <= 90.0
    });
    let ready = Geom {
        geometry: if dense && on_earth {
            crate::postgis::densify(&b.geometry, densify_step(&b.geometry, DENSIFY_DEGREES)?)
        } else {
            b.geometry.clone()
        },
        crs: b.crs.clone(),
        zm: b.zm.clone(),
        surface: None,
        prepared: Default::default(),
    };
    let moved = Arc::new(crate::crs::transform_geom(&ready, to)?);
    if keep {
        MOVED.with(|m| {
            let mut m = m.borrow_mut();
            if m.len() >= MOVED_KEPT {
                m.remove(0);
            }
            m.push(Moved {
                dense,
                from: b.crs.clone(),
                to: to.clone(),
                source: b.geometry.clone(),
                moved: Arc::clone(&moved),
            });
        });
    }
    Some(moved)
}

/// A geometry in Mercator or another projection of the whole world
/// ([`is_measured_on_the_ground`](crate::crs::is_measured_on_the_ground)) in longitude and
/// latitude, for the measures in metres (#1795): its edges are straight in the projection, so
/// the long ones are densified first, to about a kilometre. The longitudes go on past 180
/// degrees where the projection does (EPSG:3832, centred on the Pacific).
pub(crate) fn on_the_ground(g: &Geom) -> Option<Geom> {
    const STEP: f64 = DENSIFY_DEGREES * 111_320.0;
    let lon0 = crate::crs::stretched_from(&g.crs)?;
    if g.surface.is_some() {
        return crate::crs::transform_geom(g, &Crs::Crs84);
    }
    let r = g.geometry.bounding_rect()?;
    let step = STEP.max(2.0 * (r.width() + r.height()) / DENSIFY_POINTS);
    let dense = crate::postgis::densify(&g.geometry, step);
    let mut ground = crate::crs::transform(&dense, &g.crs, &Crs::Crs84)?;
    if lon0 != 0.0 {
        ground = ground.map_coords(|c| Coord {
            x: c.x - 360.0 * ((c.x - lon0) / 360.0).round(),
            y: c.y,
        });
    }
    Some(Geom::new(ground, Crs::Crs84))
}

/// The distance in metres of `geof:distance`: measured in the CRS of `a`, as GeoSPARQL 1.1
/// has it, and on the ground when that is Mercator or equidistant cylindrical (#1795, #2054).
pub(crate) fn distance_in_metres(a: &Geom, b: &Geom) -> Option<f64> {
    if !is_measured_on_the_ground(&a.crs) || same_space(a, b) {
        return metric_distance(a, &*aligned(a, b)?);
    }
    if strict_crs() {
        return None;
    }
    // `b` straight into longitude and latitude, not by way of the projection.
    let a = on_the_ground(a)?;
    if b.crs.is_geographic() {
        metric_distance(&a, b)
    } else {
        metric_distance(&a, &crate::crs::transform_geom(b, &Crs::Crs84)?)
    }
}

/// The geometry and the unit of a measure that takes one (GeoSPARQL 1.1's `geof:length`,
/// `geof:area`, `geof:perimeter`, `geof:size`): `(geometry)` or `(geometry, unit)` (#786).
fn measured(args: &[Term]) -> Option<(&Term, Option<&Term>)> {
    match args {
        [a] => Some((a, None)),
        [a, u] => Some((a, Some(u))),
        _ => None,
    }
}

/// Metres in one of a length unit the measures take (metres when none is given), or `None` for
/// a unit they cannot convert to.
fn metres_in(unit: Option<&Term>) -> Option<f64> {
    match unit_iri(unit)? {
        "metre" => Some(1.0),
        "kilometre" => Some(1000.0),
        _ => None,
    }
}

/// Square metres in one of an area unit: square metres or kilometres, or the metre or
/// kilometre the area is squared from (square metres when no unit is given).
fn square_metres_in(unit: Option<&Term>) -> Option<f64> {
    match unit_iri(unit)? {
        "metre" | "squareMetre" => Some(1.0),
        "kilometre" | "squareKilometre" => Some(1e6),
        _ => None,
    }
}

fn unit_iri(t: Option<&Term>) -> Option<&str> {
    match t {
        None => Some("metre"),
        Some(Term::NamedNode(n)) => n.as_str().strip_prefix(UOM),
        _ => None,
    }
}

/// WGS84 semi-major axis and first eccentricity squared.
const WGS84_A: f64 = 6_378_137.0;
const WGS84_E2: f64 = 0.006_694_379_990_141_316;

/// Metres per degree of latitude and of longitude at latitude `lat` (degrees), on the WGS84
/// ellipsoid: the meridional radius and the radius of the parallel.
fn metres_per_degree(lat: f64) -> (f64, f64) {
    let (s, c) = lat.to_radians().sin_cos();
    let w = 1.0 - WGS84_E2 * s * s;
    let n = WGS84_A / w.sqrt();
    let m = WGS84_A * (1.0 - WGS84_E2) / (w * w.sqrt());
    let k = std::f64::consts::PI / 180.0;
    (m * k, n * c * k)
}

/// A plane tangent to the WGS84 ellipsoid at one point, in metres: exact at the point, and
/// within a millimetre over tens of metres around it.
struct Tangent {
    origin: Coord<f64>,
    kx: f64,
    ky: f64,
}

impl Tangent {
    fn at(origin: Coord<f64>) -> Self {
        let (ky, kx) = metres_per_degree(origin.y);
        Self { origin, kx, ky }
    }

    fn forward(&self, g: &Geometry<f64>) -> Geometry<f64> {
        g.map_coords(|c| Coord {
            x: (c.x - self.origin.x) * self.kx,
            y: (c.y - self.origin.y) * self.ky,
        })
    }

    fn inverse(&self, c: Coord<f64>) -> Coord<f64> {
        Coord {
            x: c.x / self.kx + self.origin.x,
            y: c.y / self.ky + self.origin.y,
        }
    }
}

/// Up to this distance the tangent plane at the point gives the distance to well under a
/// millimetre; beyond, the closest point found in it is measured on the ellipsoid.
const TANGENT_EXACT: f64 = 50.0;

/// Distance in metres from a point to a geometry on geographic coordinates: the closest point
/// is found in the plane tangent at the point, and its distance measured on the ellipsoid
/// (Karney's geodesic), as PostGIS does for `geography` on the spheroid.
fn point_metric_distance(p: Point<f64>, g: &Geometry<f64>) -> Option<f64> {
    let plane = Tangent::at(p.0);
    let projected = plane.forward(g);
    match projected.closest_point(&Point::new(0.0, 0.0)) {
        Closest::Intersection(_) => Some(0.0),
        Closest::SinglePoint(c) => {
            let d = c.x().hypot(c.y());
            Some(if d <= TANGENT_EXACT {
                d
            } else {
                Geodesic.distance(p, Point(plane.inverse(c.0)))
            })
        }
        Closest::Indeterminate => Some(Euclidean.distance(&Point::new(0.0, 0.0), &projected)),
    }
}

/// Whether `g` has no coordinates, also a collection of empty geometries.
fn blank(g: &Geometry<f64>) -> bool {
    match g {
        Geometry::GeometryCollection(c) => c.0.iter().all(blank),
        g => g.is_empty(),
    }
}

/// `g` without its empty parts, which `geo` measures as distance 0 or the largest number;
/// `None` when there is nothing else (#2276).
pub(crate) fn full(g: &Geom) -> Option<std::borrow::Cow<'_, Geom>> {
    fn any_empty(g: &Geometry<f64>) -> bool {
        match g {
            Geometry::MultiLineString(m) => m.0.iter().any(|l| l.is_empty()),
            Geometry::MultiPolygon(m) => m.0.iter().any(|p| p.is_empty()),
            Geometry::GeometryCollection(c) => c.0.iter().any(|g| blank(g) || any_empty(g)),
            _ => false,
        }
    }
    fn filled(g: &Geometry<f64>) -> Geometry<f64> {
        match g {
            Geometry::MultiLineString(m) => Geometry::MultiLineString(geo::MultiLineString(
                m.0.iter().filter(|l| !l.is_empty()).cloned().collect(),
            )),
            Geometry::MultiPolygon(m) => Geometry::MultiPolygon(geo::MultiPolygon(
                m.0.iter().filter(|p| !p.is_empty()).cloned().collect(),
            )),
            Geometry::GeometryCollection(c) => Geometry::GeometryCollection(
                geo::GeometryCollection(c.0.iter().filter(|g| !blank(g)).map(filled).collect()),
            ),
            other => other.clone(),
        }
    }
    use std::borrow::Cow;
    if blank(&g.geometry) {
        None
    } else if any_empty(&g.geometry) {
        Some(Cow::Owned(Geom::new(filled(&g.geometry), g.crs.clone())))
    } else {
        Some(Cow::Borrowed(g))
    }
}

/// Geometries with at least this many pairs of coordinates are measured by loops that stop.
const MANY_PAIRS: usize = 1 << 24;

/// `geo`'s distance between two geometries, which stops with the call it runs in.
pub(crate) fn distance(a: &Geometry<f64>, b: &Geometry<f64>) -> f64 {
    use geo::CoordsIter;
    if a.coords_count().saturating_mul(b.coords_count()) < MANY_PAIRS {
        return Euclidean.distance(a, b);
    }
    Euclidean.distance(&ticking(a), &ticking(b)).0
}

/// The distance in the plane of the coordinates, in their unit; `None`, no value, when either
/// geometry is empty, as in PostGIS (#2276).
pub(crate) fn plane_distance(a: &Geom, b: &Geom) -> Option<f64> {
    Some(distance(&full(a)?.geometry, &full(b)?.geometry))
}

/// Whether a distance test between `a` and `b` is false because one of them is empty: nothing
/// is near an empty geometry, as in PostGIS (#2276).
pub(crate) fn nothing_near(a: &Geom, b: &Geom) -> bool {
    blank(&a.geometry) || blank(&b.geometry)
}

/// The distance in the plane of the projected CRS both are in, from the CRS's own unit to
/// metres; `None` when the unit is not known (#529).
pub(crate) fn planar_distance(a: &Geom, b: &Geom) -> Option<f64> {
    Some(plane_distance(a, b)? * crate::crs::metres_or_note(&a.crs)?)
}

/// The distance in metres between two geometries in one coordinate space.
pub(crate) fn metric_distance(a: &Geom, b: &Geom) -> Option<f64> {
    if !one_space(a, b) {
        return None;
    }
    let (a, b) = (&*full(a)?, &*full(b)?);
    if is_measured_on_the_ground(&a.crs) {
        return metric_distance(&on_the_ground(a)?, &on_the_ground(b)?);
    }
    if !a.crs.is_geographic() {
        return planar_distance(a, b);
    }
    if let (Geometry::Point(p), Geometry::Point(q)) = (&a.geometry, &b.geometry) {
        return Some(Geodesic.distance(*p, *q));
    }
    // A point first: the second may come back as a collection.
    let (a, b) = match &b.geometry {
        Geometry::Point(_) => (&b.geometry, &a.geometry),
        other => (&a.geometry, other),
    };
    let (a, b) = crate::date_line::side_by_side(a, b);
    match (&*a, &*b) {
        (Geometry::Point(p), g) => point_metric_distance(*p, g),
        (a, b)
            if !has_area(a) && !has_area(b) && boundary(a).is_some() && boundary(b).is_some() =>
        {
            line_metric_distance(&boundary(a)?, &boundary(b)?)
        }
        (a, b) => {
            // With an area, or points among other parts: first in the plane tangent at the
            // middle of both boxes, as geo measures it (an area holding any part of the other
            // gives 0 there).
            let (ra, rb) = (a.bounding_rect()?, b.bounding_rect()?);
            let (lo, hi) = (ra.min().y.min(rb.min().y), ra.max().y.max(rb.max().y));
            let plane = Tangent::at(Coord {
                x: (ra.min().x.min(rb.min().x) + ra.max().x.max(rb.max().x)) / 2.0,
                y: (lo + hi) / 2.0,
            });
            let planar = distance(&plane.forward(a), &plane.forward(b));
            // The plane is an affine map: geometries that meet in it meet. In a small box it
            // is within a millimetre (`drift` is twice the scale change over the whole span,
            // a point is at most half the span from the middle: a quarter of it); otherwise,
            // apart, the distance is that between the rings and lines, measured where they
            // come closest.
            if planar == 0.0 || (planar * drift(lo, hi) / 4.0 < 1e-3 && planar <= TANGENT_EXACT) {
                return Some(planar);
            }
            match (boundary(a), boundary(b)) {
                (Some(sa), Some(sb)) => line_metric_distance(&sa, &sb),
                _ => Some(planar),
            }
        }
    }
}

/// How far off a distance in the plane tangent at the middle of latitudes `lo` to `hi` may
/// be, relative to it: the scale of a degree of longitude changes by tan(latitude) per
/// radian of latitude.
fn drift(lo: f64, hi: f64) -> f64 {
    let span = (hi - lo).to_radians();
    let lat = lo.abs().max(hi.abs()).min(89.0).to_radians();
    2.0 * span * lat.tan() + span * span + 1e-9
}

/// Whether a geometry has an interior of two dimensions (a polygon, possibly in a
/// collection).
fn has_area(g: &Geometry<f64>) -> bool {
    match g {
        Geometry::Polygon(_)
        | Geometry::MultiPolygon(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_) => true,
        Geometry::GeometryCollection(c) => c.iter().any(has_area),
        _ => false,
    }
}

/// A segment, as its two ends.
type Segment = (Coord<f64>, Coord<f64>);

/// The segments of a geometry's lines and of its polygons' rings, or `None` if it has a point
/// (or nothing): the distance between two such geometries that don't meet is that between
/// their segments.
fn boundary(g: &Geometry<f64>) -> Option<Vec<Segment>> {
    fn add(g: &Geometry<f64>, out: &mut Vec<Segment>) -> Option<()> {
        let mut line = |l: &LineString<f64>| -> Option<()> {
            match l.0.as_slice() {
                [] | [_] => None,
                c => {
                    out.extend(c.windows(2).map(|w| (w[0], w[1])));
                    Some(())
                }
            }
        };
        match g {
            Geometry::Line(l) => out.push((l.start, l.end)),
            Geometry::LineString(l) => line(l)?,
            Geometry::MultiLineString(m) => {
                for l in &m.0 {
                    line(l)?;
                }
            }
            Geometry::Polygon(p) => {
                line(p.exterior())?;
                for r in p.interiors() {
                    line(r)?;
                }
            }
            Geometry::MultiPolygon(m) => {
                for p in &m.0 {
                    add(&Geometry::Polygon(p.clone()), out)?;
                }
            }
            Geometry::Rect(r) => add(&Geometry::Polygon(r.to_polygon()), out)?,
            Geometry::Triangle(t) => add(&Geometry::Polygon(t.to_polygon()), out)?,
            Geometry::GeometryCollection(c) => {
                for g in c {
                    add(g, out)?;
                }
            }
            Geometry::Point(_) | Geometry::MultiPoint(_) => return None,
        }
        Some(())
    }
    let mut out = Vec::new();
    add(g, &mut out)?;
    (!out.is_empty()).then_some(out)
}

/// The closest points of segments `a` and `b` in a plane, and their distance (0 where they
/// meet).
fn segment_closest(
    a: (Coord<f64>, Coord<f64>),
    b: (Coord<f64>, Coord<f64>),
) -> (f64, Coord<f64>, Coord<f64>) {
    let cross = |o: Coord<f64>, p: Coord<f64>, q: Coord<f64>| {
        (p.x - o.x) * (q.y - o.y) - (p.y - o.y) * (q.x - o.x)
    };
    let (d1, d2) = (cross(b.0, b.1, a.0), cross(b.0, b.1, a.1));
    let (d3, d4) = (cross(a.0, a.1, b.0), cross(a.0, a.1, b.1));
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        let t = d1 / (d1 - d2);
        let c = Coord {
            x: a.0.x + (a.1.x - a.0.x) * t,
            y: a.0.y + (a.1.y - a.0.y) * t,
        };
        return (0.0, c, c);
    }
    // Apart (or touching at an end): the closest pair has an end of one of them.
    let onto = |p: Coord<f64>, s: (Coord<f64>, Coord<f64>)| {
        let (dx, dy) = (s.1.x - s.0.x, s.1.y - s.0.y);
        let len = dx * dx + dy * dy;
        let t = if len > 0.0 {
            (((p.x - s.0.x) * dx + (p.y - s.0.y) * dy) / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = Coord {
            x: s.0.x + dx * t,
            y: s.0.y + dy * t,
        };
        ((p.x - q.x).hypot(p.y - q.y), q)
    };
    let mut best = (f64::INFINITY, a.0, b.0);
    for (p, s, p_on_a) in [
        (a.0, b, true),
        (a.1, b, true),
        (b.0, a, false),
        (b.1, a, false),
    ] {
        let (d, q) = onto(p, s);
        if d < best.0 {
            best = if p_on_a { (d, p, q) } else { (d, q, p) };
        }
    }
    best
}

/// Distance in metres between lines on geographic coordinates. The segments are compared in
/// the plane tangent at the middle of both, whose scale drifts away from its centre (by
/// about 1 % a degree of latitude at 50°N), so it only picks the segment pairs that may be
/// closest; each of those is measured in the plane tangent at its own middle, and on the
/// ellipsoid beyond [`TANGENT_EXACT`], as a point is (#350).
fn line_metric_distance(a: &[Segment], b: &[Segment]) -> Option<f64> {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut west, mut east) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(p, q) in a.iter().chain(b) {
        lo = lo.min(p.y).min(q.y);
        hi = hi.max(p.y).max(q.y);
        west = west.min(p.x).min(q.x);
        east = east.max(p.x).max(q.x);
    }
    if !(lo.is_finite() && hi.is_finite() && west.is_finite() && east.is_finite()) {
        return None;
    }
    let centre = Coord {
        x: (west + east) / 2.0,
        y: (lo + hi) / 2.0,
    };
    let plane = Tangent::at(centre);
    let forward = |c: Coord<f64>| Coord {
        x: (c.x - centre.x) * plane.kx,
        y: (c.y - centre.y) * plane.ky,
    };
    let drift = drift(lo, hi);
    let project = |s: &[Segment]| -> Vec<(Segment, [f64; 4])> {
        s.iter()
            .map(|&(p, q)| {
                let (p, q) = (forward(p), forward(q));
                (
                    (p, q),
                    [p.x.min(q.x), p.y.min(q.y), p.x.max(q.x), p.y.max(q.y)],
                )
            })
            .collect()
    };
    let (pa, pb) = (project(a), project(b));
    // Planar distances within `bound(d)` of the smallest planar one `d` may be the smallest
    // on the ellipsoid.
    let bound = |d: f64| d * (1.0 + drift) / (1.0 - drift).max(0.5) + 1e-6;
    // First pass: the smallest planar distance and the pairs that may come near it. Pairs
    // are found through a tree of `b`'s segments when there are many.
    let mut planar = f64::INFINITY;
    // (segment of `a`, segment of `b`, planar distance, closest points)
    let mut pairs: Vec<(usize, usize, f64, Segment)> = Vec::new();
    let mut visit = |i: usize, j: usize, planar: &mut f64| -> bool {
        let ((sa, ba), (sb, bb)) = (&pa[i], &pb[j]);
        let dx = (ba[0] - bb[2]).max(bb[0] - ba[2]).max(0.0);
        let dy = (ba[1] - bb[3]).max(bb[1] - ba[3]).max(0.0);
        if dx.hypot(dy) > bound(*planar) {
            return false;
        }
        let (d, p, q) = segment_closest(*sa, *sb);
        if d <= bound(*planar) {
            *planar = planar.min(d);
            pairs.push((i, j, d, (p, q)));
        }
        // The plane is an affine map: segments that meet in it meet.
        d == 0.0
    };
    // A first bound: from the end of `a` nearest the middle of `b`'s box to the nearest end
    // of `b`. Only segments within reach of the other's box can then be closest.
    let boxed = |s: &[(Segment, [f64; 4])]| {
        s.iter().fold(
            [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ],
            |r, (_, b)| {
                [
                    r[0].min(b[0]),
                    r[1].min(b[1]),
                    r[2].max(b[2]),
                    r[3].max(b[3]),
                ]
            },
        )
    };
    let (box_a, box_b) = (boxed(&pa), boxed(&pb));
    let gap = |b: &[f64; 4], r: &[f64; 4]| {
        let dx = (b[0] - r[2]).max(r[0] - b[2]).max(0.0);
        let dy = (b[1] - r[3]).max(r[1] - b[3]).max(0.0);
        dx.hypot(dy)
    };
    let nearest = |s: &[(Segment, [f64; 4])], c: Coord<f64>| {
        s.iter().map(|((p, _), _)| *p).min_by(|p, q| {
            (p.x - c.x)
                .hypot(p.y - c.y)
                .total_cmp(&(q.x - c.x).hypot(q.y - c.y))
        })
    };
    let from = nearest(
        &pa,
        Coord {
            x: (box_b[0] + box_b[2]) / 2.0,
            y: (box_b[1] + box_b[3]) / 2.0,
        },
    )?;
    let to = nearest(&pb, from)?;
    let seed = bound((from.x - to.x).hypot(from.y - to.y));
    let ia: Vec<usize> = (0..pa.len())
        .filter(|&i| gap(&pa[i].1, &box_b) <= seed)
        .collect();
    let ib: Vec<usize> = (0..pb.len())
        .filter(|&j| gap(&pb[j].1, &box_a) <= seed)
        .collect();
    if ia.len() * ib.len() <= 1024 {
        for &i in &ia {
            for &j in &ib {
                if visit(i, j, &mut planar) {
                    return Some(0.0);
                }
            }
        }
    } else {
        use rstar::primitives::{GeomWithData, Rectangle};
        use rstar::{AABB, RTree};
        let tree = RTree::bulk_load(
            ib.iter()
                .map(|&j| {
                    let r = pb[j].1;
                    GeomWithData::new(Rectangle::from_corners([r[0], r[1]], [r[2], r[3]]), j)
                })
                .collect(),
        );
        for &i in &ia {
            let (r, e) = (pa[i].1, bound(planar).min(seed));
            let envelope = AABB::from_corners([r[0] - e, r[1] - e], [r[2] + e, r[3] + e]);
            for n in tree.locate_in_envelope_intersecting(envelope) {
                if visit(i, n.data, &mut planar) {
                    return Some(0.0);
                }
            }
        }
    }
    if !planar.is_finite() {
        return None;
    }
    // In a small box the plane is exact enough.
    if planar * drift < 1e-4 && planar <= TANGENT_EXACT {
        return Some(planar);
    }
    // Second pass: each pair near the smallest measured again in the plane tangent between
    // its two closest points, twice: the second time between the closest points found the
    // first time.
    let mut best = f64::INFINITY;
    for &(i, j, d, (p, q)) in &pairs {
        if d > bound(planar) {
            continue;
        }
        let (s, t) = (a[i], b[j]);
        let mut mid = plane.inverse(Coord {
            x: (p.x + q.x) / 2.0,
            y: (p.y + q.y) / 2.0,
        });
        let mut d = f64::INFINITY;
        for _ in 0..2 {
            let local = Tangent::at(mid);
            let to = |c: Coord<f64>| Coord {
                x: (c.x - mid.x) * local.kx,
                y: (c.y - mid.y) * local.ky,
            };
            let (e, p, q) = segment_closest((to(s.0), to(s.1)), (to(t.0), to(t.1)));
            let (p, q) = (local.inverse(p), local.inverse(q));
            d = if e <= TANGENT_EXACT {
                e
            } else {
                Geodesic.distance(Point(p), Point(q))
            };
            mid = Coord {
                x: (p.x + q.x) / 2.0,
                y: (p.y + q.y) / 2.0,
            };
        }
        best = best.min(d);
    }
    best.is_finite().then_some(best)
}

/// Length of a segment on the WGS84 ellipsoid. Short segments (railway and road geometry)
/// use the mid-latitude ellipsoidal formula, which agrees with the exact geodesic to about
/// 1e-7 of their length below 2 km and costs a fraction of it; longer ones use Karney's.
fn segment_length(a: Coord<f64>, b: Coord<f64>) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let lat = (a.y + b.y) / 2.0;
    if dx.abs() < 0.02 && dy.abs() < 0.02 && lat.abs() < 85.0 {
        let (ky, kx) = metres_per_degree(lat);
        (dx * kx).hypot(dy * ky)
    } else {
        Geodesic.distance(Point(a), Point(b))
    }
}

fn ring_length(l: &LineString<f64>) -> f64 {
    l.0.windows(2).map(|w| segment_length(w[0], w[1])).sum()
}

/// The geodesic length in metres on WGS 84 of the lines of `g` (CRS84), as `geof:metricLength`
/// measures them; points and polygons add 0. The map's facets measure with it (#591).
pub fn line_metres(g: &Geometry<f64>) -> f64 {
    match g {
        Geometry::Line(l) => segment_length(l.start, l.end),
        Geometry::LineString(l) => ring_length(l),
        Geometry::MultiLineString(l) => l.0.iter().map(ring_length).sum(),
        Geometry::GeometryCollection(c) => c.iter().map(line_metres).sum(),
        _ => 0.0,
    }
}

/// A length in the plane, in the unit of the coordinates; that of a polygon is its outline's
/// (`outlines`, as `geof:metricLength` has it) or 0, as in PostGIS (#2276).
fn planar_length(g: &Geometry<f64>, outlines: bool) -> f64 {
    match g {
        Geometry::Line(l) => Euclidean.length(l),
        Geometry::LineString(l) => Euclidean.length(l),
        Geometry::MultiLineString(l) => Euclidean.length(l),
        Geometry::Polygon(p) if outlines => Euclidean.length(p.exterior()),
        // From 0, as the sum of nothing is -0.
        Geometry::GeometryCollection(c) => c
            .iter()
            .fold(0.0, |sum, g| sum + planar_length(g, outlines)),
        _ => 0.0,
    }
}

/// A length in metres; `None` in a CRS whose unit is not known (#2248).
pub(crate) fn metric_length(g: &Geom) -> Option<f64> {
    fn geodesic(g: &Geometry<f64>) -> f64 {
        match g {
            Geometry::Line(l) => segment_length(l.start, l.end),
            Geometry::LineString(l) => ring_length(l),
            Geometry::MultiLineString(l) => l.0.iter().map(ring_length).sum(),
            Geometry::Polygon(p) => ring_length(p.exterior()),
            Geometry::GeometryCollection(c) => c.iter().map(geodesic).sum(),
            _ => 0.0,
        }
    }
    if g.crs.is_geographic() {
        return Some(geodesic(&g.geometry) + 0.0);
    }
    if is_measured_on_the_ground(&g.crs)
        && let Some(ground) = on_the_ground(g)
    {
        return Some(geodesic(&ground.geometry) + 0.0);
    }
    match planar_length(&g.geometry, true) {
        // A point has no length in any unit.
        0.0 => Some(0.0),
        length => Some(length * crate::crs::metres_or_note(&g.crs)?),
    }
}

pub(crate) fn as_linestring(g: &Geometry<f64>) -> Option<&LineString<f64>> {
    match g {
        Geometry::LineString(l) => Some(l),
        _ => None,
    }
}

fn line_substring(l: &LineString<f64>, from: f64, to: f64) -> Option<Geometry<f64>> {
    if !(0.0..=1.0).contains(&from) || !(0.0..=1.0).contains(&to) || from > to {
        return None;
    }
    let total = Euclidean.length(l);
    if total == 0.0 {
        return Some(Geometry::Point(Point(*l.0.first()?)));
    }
    let (a, b) = (from * total, to * total);
    let mut out = Vec::new();
    let mut walked = 0.0;
    for w in l.0.windows(2) {
        let seg = Euclidean.distance(Point(w[0]), Point(w[1]));
        let (s, e) = (walked, walked + seg);
        let at = |d: f64| {
            let t = if seg == 0.0 { 0.0 } else { (d - s) / seg };
            Coord {
                x: w[0].x + (w[1].x - w[0].x) * t,
                y: w[0].y + (w[1].y - w[0].y) * t,
            }
        };
        if e >= a && s <= b {
            if out.is_empty() {
                out.push(at(a.max(s)));
            }
            out.push(at(b.min(e)));
        }
        walked = e;
        if walked > b {
            break;
        }
    }
    out.dedup();
    Some(if out.len() == 1 {
        Geometry::Point(Point(out[0]))
    } else {
        Geometry::LineString(LineString(out))
    })
}

pub fn function_table() -> FunctionTable {
    let mut t: FunctionTable = Vec::new();
    let mut add = |ns: &str, name: &str, f: Func| {
        t.push((NamedNode::new_unchecked(format!("{ns}{name}")), f));
    };

    // Simple Features topological relations (GeoSPARQL 1.1 §9 and PostGIS ST_<Relation>),
    // with fast paths for points and polygons (predicate.rs, fast.rs).
    let relations: [(&str, &str); 10] = [
        ("sfEquals", "ST_Equals"),
        ("sfDisjoint", "ST_Disjoint"),
        ("sfIntersects", "ST_Intersects"),
        ("sfTouches", "ST_Touches"),
        ("sfCrosses", "ST_Crosses"),
        ("sfWithin", "ST_Within"),
        ("sfContains", "ST_Contains"),
        ("sfOverlaps", "ST_Overlaps"),
        // geof:ehCovers/ehCoveredBy use GeoSPARQL's stricter patterns (geosparql11.rs).
        ("", "ST_Covers"),
        ("", "ST_CoveredBy"),
    ];
    // The `geof:` form computes in the first geometry's CRS (#525); the `st:` one refuses
    // two CRSs, as PostGIS does.
    for (geof_name, st_name) in relations {
        for name in [geof_name, st_name] {
            if name.is_empty() {
                continue;
            }
            let f: Func = func(move |args: &[Term]| {
                let [a, b] = args else { return None };
                let (a, b) = (geom(a)?, geom(b)?);
                boolean(crate::predicate::simple_features(name, &a, &b)?)
            });
            add(if name == geof_name { GEOF } else { ST }, name, f);
        }
    }

    // Whether the bounding boxes of two geometries meet, as PostGIS's `&&` operator: the
    // test of Jena's spatial index (`spatial:withinBox` searching for features).
    add(
        ST,
        "ST_EnvelopesIntersect",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            boolean(crate::predicate::envelopes_intersect(&a, &b)?)
        }),
    );

    add(
        GEOF,
        "relate",
        func(|args| {
            let [a, b, Term::Literal(p)] = args else {
                return None;
            };
            let (a, b) = (geom(a)?, geom(b)?);
            let b = aligned(&a, &b)?;
            boolean(crate::fast::matrix_of(&a, &b).matches(p.value()).ok()?)
        }),
    );

    // Measurement.
    add(
        GEOF,
        "distance",
        func(|args| {
            let (a, b, unit) = match args {
                [a, b] => (a, b, None),
                [a, b, u] => (a, b, Some(u)),
                _ => return None,
            };
            let (a, b) = (geom(a)?, geom(b)?);
            match unit_iri(unit)? {
                "metre" => double(distance_in_metres(&a, &b)?),
                "kilometre" => double(distance_in_metres(&a, &b)? / 1000.0),
                "degree" if a.crs.is_geographic() => {
                    let b = aligned(&a, &b)?;
                    double(plane_distance(&a, &b)?)
                }
                _ => None,
            }
        }),
    );
    add(
        ST,
        "ST_DistanceSphere",
        func(|args| {
            let [a, b] = args else { return None };
            double(metric_distance(&*geom(a)?, &*geom(b)?)?)
        }),
    );
    add(
        ST,
        "ST_Distance",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            double(plane_distance(&a, &b)?)
        }),
    );
    add(
        ST,
        "ST_DWithin",
        func(|args| {
            let [a, b, d] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            let d = num(d)?;
            boolean(plane_distance(&a, &b).is_some_and(|x| x <= d))
        }),
    );
    add(
        ST,
        "ST_DWithinSphere",
        func(|args| {
            let [a, b, d] = args else { return None };
            let (a, b, d) = (geom(a)?, geom(b)?, num(d)?);
            one_space(&a, &b).then_some(())?;
            boolean(!nothing_near(&a, &b) && metric_distance(&a, &b)? <= d)
        }),
    );
    let metric_len: Func = func(|args| {
        let [a] = args else { return None };
        double(metric_length(&*geom(a)?)?)
    });
    add(GEOF, "metricLength", Arc::clone(&metric_len));
    // GeoSPARQL 1.1's form with a unit (#786), in metres or kilometres on any CRS whose
    // length `geof:metricLength` gives.
    add(
        GEOF,
        "length",
        func(|args| {
            let (a, unit) = measured(args)?;
            double(metric_length(&*geom(a)?)? / metres_in(unit)?)
        }),
    );
    add(ST, "ST_LengthSpheroid", metric_len);
    add(
        ST,
        "ST_Length",
        func(|args| {
            let [a] = args else { return None };
            double(planar_length(&geom(a)?.geometry, false))
        }),
    );
    let metric_area: Func = func(|args| {
        let [a] = args else { return None };
        double(geom(a)?.metric_area()?)
    });
    add(GEOF, "metricArea", metric_area);
    add(
        GEOF,
        "area",
        func(|args| {
            let (a, unit) = measured(args)?;
            double(geom(a)?.metric_area()? / square_metres_in(unit)?)
        }),
    );
    // Perimeter: the length of every ring (GeoSPARQL 1.1 geof:perimeter, metricPerimeter).
    let perimeter = |args: &[Term]| -> Option<f64> {
        let [a] = args else { return None };
        let g = geom(a)?;
        let mut rings = Vec::new();
        let mut push = |p: &geo::Polygon<f64>| {
            rings.push(p.exterior().clone());
            rings.extend(p.interiors().iter().cloned());
        };
        fn walk(g: &Geometry<f64>, push: &mut dyn FnMut(&geo::Polygon<f64>)) {
            match g {
                Geometry::Polygon(p) => push(p),
                Geometry::MultiPolygon(m) => m.0.iter().for_each(&mut *push),
                Geometry::Rect(r) => push(&r.to_polygon()),
                Geometry::Triangle(t) => push(&t.to_polygon()),
                Geometry::GeometryCollection(c) => c.0.iter().for_each(|g| walk(g, push)),
                _ => {}
            }
        }
        walk(&g.geometry, &mut push);
        let rings = Geometry::MultiLineString(geo::MultiLineString(rings));
        metric_length(&Geom::new(rings, g.crs.clone()))
    };
    add(
        GEOF,
        "metricPerimeter",
        func(move |args| double(perimeter(args)?)),
    );
    add(
        GEOF,
        "perimeter",
        func(move |args| {
            let (a, unit) = measured(args)?;
            double(perimeter(std::slice::from_ref(a))? / metres_in(unit)?)
        }),
    );
    // Size: length of curves, area of surfaces, 0 for points (GeoSPARQL 1.1 geof:size).
    let size = |args: &[Term]| -> Option<f64> {
        let (a, unit) = measured(args)?;
        let g = geom(a)?;
        Some(match g.geometry.dimensions() {
            Dimensions::TwoDimensional => g.metric_area()? / square_metres_in(unit)?,
            Dimensions::OneDimensional => metric_length(&g)? / metres_in(unit)?,
            _ => 0.0,
        })
    };
    add(
        GEOF,
        "metricSize",
        func(move |args| {
            let [_] = args else { return None };
            double(size(args)?)
        }),
    );
    add(GEOF, "size", func(move |args| double(size(args)?)));
    add(
        ST,
        "ST_Area",
        func(|args| {
            let [a] = args else { return None };
            double(geom(a)?.geometry.unsigned_area())
        }),
    );

    // Accessors.
    add(
        GEOF,
        "dimension",
        func(|args| {
            let [a] = args else { return None };
            integer(geom(a)?.dimension())
        }),
    );
    add(
        GEOF,
        "isEmpty",
        func(|args| {
            let [a] = args else { return None };
            boolean(geom(a)?.is_empty())
        }),
    );
    add(
        GEOF,
        "getSRID",
        func(|args| {
            let [a] = args else { return None };
            let iri = geom(a)?.crs.iri().to_owned();
            Some(Literal::new_typed_literal(iri, xsd::ANY_URI).into())
        }),
    );
    add(
        GEOF,
        "numGeometries",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            if let Some(s) = &g.surface {
                use crate::literal::SurfaceKind as K;
                return integer(match s.kind {
                    K::Point | K::LineString | K::Polygon | K::Triangle => 1,
                    _ => s.patches.len(),
                } as i64);
            }
            integer(match &g.geometry {
                Geometry::MultiPoint(m) => m.0.len(),
                Geometry::MultiLineString(m) => m.0.len(),
                Geometry::MultiPolygon(m) => m.0.len(),
                Geometry::GeometryCollection(c) => c.0.len(),
                _ => 1,
            } as i64)
        }),
    );
    for (name, pick) in [("minX", 0usize), ("minY", 1), ("maxX", 2), ("maxY", 3)] {
        let f: Func = func(move |args| {
            let [a] = args else { return None };
            let r = geom(a)?.geometry.bounding_rect()?;
            double([r.min().x, r.min().y, r.max().x, r.max().y][pick])
        });
        add(GEOF, name, Arc::clone(&f));
        add(ST, ["ST_XMin", "ST_YMin", "ST_XMax", "ST_YMax"][pick], f);
    }
    for (name, pick) in [("ST_X", 0usize), ("ST_Y", 1)] {
        add(
            ST,
            name,
            func(move |args| {
                let [a] = args else { return None };
                let Geometry::Point(p) = geom(a)?.geometry else {
                    return None;
                };
                double(if pick == 0 { p.x() } else { p.y() })
            }),
        );
    }
    add(
        ST,
        "ST_NPoints",
        func(|args| {
            let [a] = args else { return None };
            integer(geo::CoordsIter::coords_count(&geom(a)?.geometry) as i64)
        }),
    );
    for (name, last) in [("ST_StartPoint", false), ("ST_EndPoint", true)] {
        add(
            ST,
            name,
            func(move |args| {
                let [a] = args else { return None };
                let g = geom(a)?;
                if !last {
                    // The first point of any geometry, as in PostGIS; only a line has a last.
                    return crate::vertical::vertex(&g, 0);
                }
                let n = as_linestring(&g.geometry)?.0.len().checked_sub(1)?;
                crate::vertical::vertex(&g, n)
            }),
        );
    }

    // Constructors and outputs.
    add(
        ST,
        "ST_MakePoint",
        func(|args| match args {
            [x, y] => Some(wkt_literal(
                &Geometry::Point(Point::new(num(x)?, num(y)?)),
                &Crs::Crs84,
            )),
            // PostGIS ST_MakePoint(x, y, z [, m]).
            [x, y, z, m @ ..] if m.len() <= 1 => crate::postgis_zm::point_zm(
                num(x)?,
                num(y)?,
                Some(num(z)?),
                match m.first() {
                    Some(t) => Some(num(t)?),
                    None => None,
                },
                Crs::Crs84,
            ),
            _ => None,
        }),
    );
    add(
        GEOF,
        "asWKT",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            if g.surface.is_some() {
                return Some(crate::literal::geom_literal(&g));
            }
            Some(wkt_literal(&g.geometry, &g.crs))
        }),
    );
    add(
        ST,
        "ST_AsText",
        func(|args| {
            let [a] = args else { return None };
            Some(Literal::from(crate::literal::postgis_text(&*geom(a)?, false)).into())
        }),
    );

    // Processing.
    let envelope: Func = func(|args| {
        let [a] = args else { return None };
        let g = geom(a)?;
        let r = g.geometry.bounding_rect()?;
        // A flat box is a line, and that of one place a point, as in PostGIS (#2392).
        let shape = match (r.width() == 0.0, r.height() == 0.0) {
            (true, true) => Geometry::Point(r.min().into()),
            (false, false) => Geometry::Polygon(r.to_polygon()),
            _ => Geometry::LineString(LineString(vec![r.min(), r.max()])),
        };
        Some(literal_like(&shape, &g.crs, a))
    });
    add(GEOF, "envelope", Arc::clone(&envelope));
    add(ST, "ST_Envelope", envelope);
    let centroid: Func = func(|args| {
        let [a] = args else { return None };
        let g = geom(a)?;
        Some(wkt_literal(
            &Geometry::Point(g.geometry.centroid()?),
            &g.crs,
        ))
    });
    add(GEOF, "centroid", Arc::clone(&centroid));
    add(ST, "ST_Centroid", centroid);
    let hull: Func = func(|args| {
        let [a] = args else { return None };
        let g = geom(a)?;
        Some(literal_like(&convex_hull(&g.geometry), &g.crs, a))
    });
    add(GEOF, "convexHull", Arc::clone(&hull));
    add(ST, "ST_ConvexHull", hull);
    add(
        GEOF,
        "buffer",
        func(|args| {
            let (a, r, unit) = match args {
                [a, r] => (a, r, None),
                [a, r, u] => (a, r, Some(u)),
                _ => return None,
            };
            let (g, r) = (geom(a)?, num(r)?);
            if !r.is_finite() {
                return None;
            }
            if g.geometry.is_empty() {
                return Some(wkt_literal(
                    &Geometry::MultiPolygon(geo::MultiPolygon(vec![])),
                    &g.crs,
                ));
            }
            let parts = match (unit_iri(unit)?, g.crs.is_geographic()) {
                ("metre", true) => metre_buffer(&g.geometry, r)?,
                ("metre", false) if is_measured_on_the_ground(&g.crs) => {
                    let ground = on_the_ground(&g)?;
                    let grown = Geometry::MultiPolygon(metre_buffer(&ground.geometry, r)?);
                    match crate::crs::transform(&grown, &Crs::Crs84, &g.crs)? {
                        Geometry::MultiPolygon(parts) => parts,
                        _ => return None,
                    }
                }
                ("metre", false) => {
                    buffer_parts(&g.geometry, r / crate::crs::metres_or_note(&g.crs)?)
                }
                ("degree", true) => buffer_parts(&g.geometry, r),
                _ => return None,
            };
            Some(literal_like(&one_or_more(parts), &g.crs, a))
        }),
    );
    add(
        ST,
        "ST_Buffer",
        func(|args| {
            let [a, r] = args else { return None };
            let (g, r) = (geom(a)?, num(r)?);
            if !r.is_finite() {
                return None;
            }
            let buffered = if g.geometry.is_empty() {
                geo::MultiPolygon(vec![])
            } else {
                buffer_parts(&g.geometry, r)
            };
            Some(wkt_literal(&one_or_more(buffered), &g.crs))
        }),
    );
    // Set operations on any mix of points, lines and polygons (setops.rs).
    use crate::setops::SetOp;
    let ops: [(&str, &str, SetOp); 4] = [
        ("intersection", "ST_Intersection", SetOp::Intersection),
        ("union", "ST_Union", SetOp::Union),
        ("difference", "ST_Difference", SetOp::Difference),
        ("symDifference", "ST_SymDifference", SetOp::SymDifference),
    ];
    for (geof_name, st_name, op) in ops {
        for geosparql in [true, false] {
            let f: Func = func(move |args| {
                let [a, b] = args else { return None };
                let (a, b) = (geom(a)?, geom(b)?);
                // In the first geometry's CRS for `geof:` (#525); one CRS for `st:`.
                let b = if geosparql {
                    aligned(&a, &b)?
                } else {
                    one_space(&a, &b).then_some(Aligned::Same(&b))?
                };
                let r = crate::setops::set_operation(op, &a, &b);
                Some(literal_like(&r, &a.crs, &args[0]))
            });
            if geosparql {
                add(GEOF, geof_name, f);
            } else {
                add(ST, st_name, f);
            }
        }
    }
    add(
        ST,
        "ST_Simplify",
        func(|args| {
            let [a, tol] = args else { return None };
            let g = geom(a)?;
            let tol = num(tol)?;
            // Seen from above, as other lines are. A ring that would collapse stays.
            let simplified = crate::vertical::rewritten(&g, |line, part| {
                if part == Part::Points {
                    return line.to_vec();
                }
                let flat: geo::LineString<f64> = line.iter().map(|p| (p[0], p[1])).collect();
                let kept = geo::SimplifyIdx::simplify_idx(&flat, tol);
                if part == Part::Ring && kept.len() < 4 {
                    return line.to_vec();
                }
                kept.into_iter().map(|i| line[i]).collect()
            });
            if simplified.is_some() {
                return simplified;
            }
            let out = match &g.geometry {
                Geometry::LineString(l) => Geometry::LineString(l.simplified(tol)),
                Geometry::MultiLineString(l) => Geometry::MultiLineString(l.simplified(tol)),
                Geometry::Polygon(p) => Geometry::Polygon(p.simplified(tol)),
                Geometry::MultiPolygon(p) => Geometry::MultiPolygon(p.simplified(tol)),
                other => other.clone(),
            };
            Some(wkt_literal(&out, &g.crs))
        }),
    );
    add(
        ST,
        "ST_Reverse",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let vertical = crate::vertical::rewritten(&g, |points, part| match part {
                Part::Points => points.to_vec(),
                _ => points.iter().rev().copied().collect(),
            });
            if vertical.is_some() {
                return vertical;
            }
            Some(wkt_literal(&crate::postgis::reversed(&g.geometry), &g.crs))
        }),
    );
    add(
        ST,
        "ST_ClosestPoint",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            let line = crate::postgis::shortest_line(&a.geometry, &b.geometry)?;
            let closest = Geometry::Point(Point(line.start));
            Some(wkt_literal(&closest, &a.crs))
        }),
    );

    // Linear referencing (PostGIS semantics: fractions of the planar 2-D length).
    add(
        ST,
        "ST_LineLocatePoint",
        func(|args| {
            let [l, p] = args else { return None };
            let (l, p) = (geom(l)?, geom(p)?);
            one_space(&l, &p).then_some(())?;
            let Geometry::Point(p) = p.geometry else {
                return None;
            };
            match &l.geometry {
                // Measured as one line, as `tt:locate` measures it (#787).
                Geometry::MultiLineString(_) => double(crate::rail::multi_line_locate(&l, p.0)?),
                g => double(as_linestring(g)?.line_locate_point(&p)?),
            }
        }),
    );
    add(
        ST,
        "ST_LineInterpolatePoint",
        func(|args| {
            let [l, f] = args else { return None };
            let g = geom(l)?;
            let f = num(f)?;
            if !(0.0..=1.0).contains(&f) {
                return None;
            }
            let p = match &g.geometry {
                Geometry::MultiLineString(_) => Point(crate::rail::multi_line_point(&g, f)?),
                l => Euclidean.point_at_ratio_from_start(as_linestring(l)?, f)?,
            };
            Some(wkt_literal(&Geometry::Point(p), &g.crs))
        }),
    );
    add(
        ST,
        "ST_LineSubstring",
        func(|args| {
            let [l, a, b] = args else { return None };
            let g = geom(l)?;
            let (a, b) = (num(a)?, num(b)?);
            let piece = match &g.geometry {
                Geometry::MultiLineString(_) => {
                    if !(0.0..=1.0).contains(&a) || !(0.0..=1.0).contains(&b) || a > b {
                        return None;
                    }
                    crate::rail::multi_line_substring(&g, a, b)?
                }
                l => line_substring(as_linestring(l)?, a, b)?,
            };
            Some(wkt_literal(&piece, &g.crs))
        }),
    );
    crate::geosparql11::add_functions(&mut add);
    crate::postgis::add_functions(&mut add);
    crate::postgis_processing::add_functions(&mut add);
    crate::postgis_zm::add_functions(&mut add);
    crate::postgis_shapes::add_functions(&mut add);
    crate::postgis_p2::add_functions(&mut add);
    crate::postgis_3d::add_functions(&mut add);
    crate::dggs::add_functions(&mut add);
    crate::mvt::add_functions(&mut add);
    crate::rail::add_functions(&mut add);
    crate::formats::add_functions(&mut add);
    crate::letters::add_functions(&mut add);
    crate::pipeline::add_functions(&mut add);
    crate::srs::add_functions(&mut add);
    crate::postgis::add_aliases(&mut t);
    crate::jena::add_functions(&mut t);
    t.into_iter()
        .map(|(name, f)| {
            let keeps_2d = KEEP_2D.iter().any(|k| name.as_str().ends_with(k));
            let f = if keeps_2d { f } else { zm_aware(f) };
            let local = name.as_str().strip_prefix(ST);
            let f = if local.is_some_and(|n| ONE_SPACE.contains(&n)) {
                in_one_space(f)
            } else {
                f
            };
            (name, contain_panics(f))
        })
        .collect()
}

/// Turns a panic inside a function (a bug here or in a geometry library, typically on NaN,
/// infinite or empty input) into a SPARQL error for that call, as PostGIS raises an error,
/// instead of unwinding through the query evaluator.
fn contain_panics(f: Func) -> Func {
    func(move |args| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(args)))
            .ok()
            .flatten()
    })
}

/// Functions whose result PostGIS writes in 2-D even for 3-D input (by local name).
const KEEP_2D: [&str; 9] = [
    "ST_Force2D",
    "#Box2D",
    "/centroid",
    "ST_Centroid",
    "/envelope",
    "ST_Envelope",
    "ST_MakeEnvelope",
    "ST_AsText",
    "/boundingCircle",
];

/// The `st:` functions of several geometries that don't call [`one_space`] themselves, most of
/// them with a point or a box beside the geometry they are about: [`in_one_space`] does it for
/// them (#2011). `tests/mixed_crs.rs` finds a function that is missing here.
const ONE_SPACE: [&str; 12] = [
    "ST_AddPoint",
    "ST_Angle",
    "ST_Azimuth",
    "ST_DistanceSpheroid",
    "ST_LargestEmptyCircle",
    "ST_MakePolygon",
    "ST_MinkowskiSum",
    "ST_RemoveIrrelevantPointsForView",
    "ST_Rotate",
    "ST_SetPoint",
    "ST_VoronoiLines",
    "ST_VoronoiPolygons",
];

/// `f`, with no value for geometries in two coordinate systems ([`one_space`]).
fn in_one_space(f: Func) -> Func {
    func(move |args| {
        let mut geometries = args.iter().filter_map(geom);
        if let Some(first) = geometries.next() {
            geometries.all(|g| one_space(&first, &g)).then_some(())?;
        }
        f(args)
    })
}

/// Runs `f` with its Z/M inputs as the sources of the Z and M of its geometry result.
fn zm_aware(f: Func) -> Func {
    func(move |args| {
        if !args.iter().any(crate::literal::may_have_zm) {
            return f(args);
        }
        let sources: Vec<Arc<Geom>> = args
            .iter()
            .filter(|a| crate::literal::may_have_zm(a))
            .filter_map(geom)
            .filter(|g| g.zm.is_some())
            .collect();
        if sources.is_empty() {
            return f(args);
        }
        crate::literal::with_zm_sources(sources, || f(args))
    })
}

/// The geodesic area of the polygons of `g`, in square metres, whichever way their rings
/// wind.
pub(crate) fn geodesic_area(g: &Geometry<f64>) -> f64 {
    use crate::date_line::area as polygon;
    match g {
        Geometry::Polygon(p) => polygon(p),
        Geometry::MultiPolygon(m) => m.0.iter().map(polygon).sum(),
        Geometry::Rect(r) => polygon(&r.to_polygon()),
        Geometry::Triangle(t) => polygon(&t.to_polygon()),
        Geometry::GeometryCollection(c) => c.0.iter().map(geodesic_area).sum(),
        _ => 0.0,
    }
}

/// PostGIS `ST_ConvexHull`: a polygon, or the point or line that the geometry lies on.
pub(crate) fn convex_hull(g: &Geometry<f64>) -> Geometry<f64> {
    if geo::HasDimensions::is_empty(g) {
        return g.clone();
    }
    hull_geometry(hull_ring_order(g.convex_hull()))
}

/// A hull that has no area as the point or line that it is: a ring needs four points.
pub(crate) fn hull_geometry(hull: geo::Polygon<f64>) -> Geometry<f64> {
    let mut points = hull.exterior().0.clone();
    points.dedup();
    if points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    match points[..] {
        [] => Geometry::Polygon(hull),
        [p] => Geometry::Point(geo::Point(p)),
        [_, _] => Geometry::LineString(LineString(points)),
        _ => Geometry::Polygon(hull),
    }
}

/// A convex hull's ring as JTS and GEOS write it: clockwise, from its lowest point (the
/// leftmost of the lowest), so results compare with theirs (GeoSPARQL benchmark R19).
pub(crate) fn hull_ring_order(p: geo::Polygon<f64>) -> geo::Polygon<f64> {
    use geo::orient::{Direction, Orient};
    let p = p.orient(Direction::Reversed);
    let (exterior, interiors) = p.into_inner();
    let mut cs = exterior.0;
    if cs.len() < 4 {
        return geo::Polygon::new(LineString(cs), interiors);
    }
    cs.pop();
    let start = (0..cs.len())
        .min_by(|&i, &j| {
            (cs[i].y, cs[i].x)
                .partial_cmp(&(cs[j].y, cs[j].x))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(0);
    cs.rotate_left(start);
    cs.push(cs[0]);
    geo::Polygon::new(LineString(cs), interiors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::literal::WKT_LITERAL;

    fn call(name: &str, args: &[Term]) -> Option<Term> {
        let table = function_table();
        let f = table
            .iter()
            .find(|(n, _)| n.as_str() == name)
            .unwrap_or_else(|| panic!("{name}"));
        (f.1)(args)
    }

    fn wkt(s: &str) -> Term {
        Literal::new_typed_literal(s, WKT_LITERAL).into()
    }

    #[test]
    fn points_added_to_a_moved_geometry_are_bounded() {
        use geo::CoordsIter;
        let zone = geom(&wkt(
            "<http://www.opengis.net/def/crs/EPSG/0/25832> POINT(0 0)",
        ))
        .unwrap()
        .crs
        .clone();
        let points = |text: &str| {
            let g = geom(&wkt(text)).unwrap();
            moved(&g, &zone, true).map(|g| g.geometry.coords_count())
        };
        // The input the fuzzer found: past the poles nothing is added (#1966).
        let found = "LINESTRING(0 -31, 6.2e-227 3.8e-227, 3.8e-227 3.8e-227, \
                     -31 1.3034546188519292e187, 1.3034546188519292e187 1.3034546188519292e187)";
        assert!(points(found).is_none_or(|n| n == 5));
        let line = wkt(
            "<http://www.opengis.net/def/crs/EPSG/0/25832> LINESTRING(500000 6600000, 501000 6601000)",
        );
        let started = std::time::Instant::now();
        assert_ne!(
            call(&format!("{GEOF}sfEquals"), &[line, wkt(found)]),
            boolean(true)
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        // A line that goes to and fro: the more often, the fewer pieces each time.
        let to_and_fro = |times: usize| {
            let corners: Vec<&str> = (0..times).map(|i| ["5 50", "15 50"][i % 2]).collect();
            points(&format!("LINESTRING({})", corners.join(", "))).unwrap()
        };
        assert_eq!(to_and_fro(2), 1001);
        assert!((9_001..=9_010).contains(&to_and_fro(10)));
        assert!(to_and_fro(1000) < 2_000, "{}", to_and_fro(1000));
        // Many areas side by side, with shared edges, still have an edge a hundredth of a
        // degree long.
        let sheets: Vec<String> = (0..400)
            .map(|i| (i % 20, 40 + i / 20))
            .map(|(x, y)| {
                let (r, t) = (x + 1, y + 1);
                format!("(({x} {y}, {r} {y}, {r} {t}, {x} {t}, {x} {y}))")
            })
            .collect();
        let n = points(&format!("MULTIPOLYGON({})", sheets.join(", "))).unwrap();
        assert!(n >= 400 * 4 * 75, "{n}");
    }

    #[test]
    fn segmentize_refuses_too_many_points() {
        let segmentize = |g: &str, d: f64| {
            call(
                &format!("{ST}ST_Segmentize"),
                &[wkt(g), Literal::from(d).into()],
            )
        };
        assert_eq!(segmentize("LINESTRING(0 0, 1 1)", 1e-9), None);
        assert_eq!(segmentize("LINESTRING(0 0, 1e200 1e200)", 1.0), None);
        assert_eq!(
            segmentize("LINESTRING(0 0, 4 0)", 2.0),
            Some(wkt("LINESTRING(0 0,2 0,4 0)"))
        );
        assert_eq!(segmentize("POINT(1 2)", 2.0), Some(wkt("POINT(1 2)")));
    }

    #[test]
    fn long_functions_stop_when_cancelled() {
        let pts = (0..2000)
            .map(|i| format!("{} {}", i % 37, i / 37))
            .collect::<Vec<_>>()
            .join(",");
        let median = format!("{ST}ST_GeometricMedian");
        let args = [
            wkt(&format!("MULTIPOINT({pts})")),
            Literal::from(0.0).into(),
            Literal::from(1_000_000_000_i64).into(),
        ];
        let started = std::time::Instant::now();
        let stop: crate::cancel::Check = Arc::new(|| true);
        assert_eq!(
            crate::cancel::scope(Some(crate::cancel::Control::new(stop)), || call(
                &median, &args
            )),
            None
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        // A tiny repeat fraction would be 10^12 points: no value instead.
        let points = format!("{ST}ST_LineInterpolatePoints");
        let line = wkt("LINESTRING(0 0, 1 1)");
        assert_eq!(
            call(&points, &[line.clone(), Literal::from(1e-12).into()]),
            None
        );
        assert!(call(&points, &[line, Literal::from(0.25).into()]).is_some());
    }

    fn val(t: Option<Term>) -> String {
        match t {
            Some(Term::Literal(l)) => l.value().to_owned(),
            other => panic!("{other:?}"),
        }
    }

    fn f(t: Option<Term>) -> f64 {
        val(t).parse().unwrap()
    }

    fn double(v: &str) -> Term {
        Literal::new_typed_literal(v, xsd::DOUBLE).into()
    }

    /// Inputs that used to panic (in this crate, `geo`'s boolean operations or the `wkt`
    /// writer) or to run for minutes. Each gives an answer or an error, quickly.
    #[test]
    fn edge_case_inputs() {
        let st = |n: &str| format!("{ST}{n}");
        let geof = |n: &str| format!("{GEOF}{n}");
        assert_eq!(
            val(call(&st("ST_Multi"), &[wkt("POLYGON EMPTY")])),
            "MULTIPOLYGON EMPTY"
        );
        assert!(call(&st("ST_Collect"), &[wkt("POLYGON EMPTY")]).is_some());
        assert!(
            call(
                &st("ST_SimplifyPolygonHull"),
                &[wkt("POLYGON EMPTY"), double("0")]
            )
            .is_some()
        );
        assert_eq!(
            val(call(
                &st("ST_Buffer"),
                &[wkt("POLYGON EMPTY"), double("-1")]
            )),
            "MULTIPOLYGON EMPTY"
        );
        assert!(call(&st("ST_Buffer"), &[wkt("POINT(0 0)"), double("NaN")]).is_none());
        assert!(
            call(
                &geof("buffer"),
                &[
                    wkt("POLYGON((0 0, 1 1, 1 0, 0 1, 0 0))"),
                    double("NaN"),
                    NamedNode::new_unchecked(format!("{UOM}metre")).into(),
                ]
            )
            .is_none()
        );
        assert!(
            call(
                &st("ST_ClipByBox2D"),
                &[wkt("POLYGON EMPTY"), wkt("LINESTRING(0 0, 1e-300 1e-300)")]
            )
            .is_some()
        );
        let started = std::time::Instant::now();
        assert!(
            call(
                &st("ST_GeometricMedian"),
                &[
                    wkt("POLYGON((0 0, 1 0, 1 1, 0 1, 0 0))"),
                    double("NaN"),
                    Literal::from(1_000_000_000).into(),
                ]
            )
            .is_none()
        );
        assert!(started.elapsed().as_secs() < 5);
        // Millions of H3 cells are an error, not minutes of work; a small area still works.
        let started = std::time::Instant::now();
        assert!(
            call(
                &st("ST_H3Cells"),
                &[wkt("POLYGON((0 0, 4 0, 4 4, 0 4, 0 0))")]
            )
            .is_none()
        );
        assert!(
            call(
                &st("ST_H3Cells"),
                &[wkt(
                    "POLYGON((0 0, 4 0, 4 4, 0 4, 0 0), (1 1, 2 1, 2 2, 1 2, 1 1))"
                )]
            )
            .is_none()
        );
        assert!(started.elapsed().as_secs() < 5);
        assert!(
            call(
                &st("ST_H3Cells"),
                &[wkt(
                    "POLYGON((10 59, 10.01 59, 10.01 59.01, 10 59.01, 10 59))"
                )]
            )
            .is_some()
        );
        // A latitude past the pole has no area to estimate (found by the geo_functions fuzz
        // target, which timed out covering most of the globe).
        let started = std::time::Instant::now();
        assert!(
            call(
                &st("ST_H3Cells"),
                &[wkt("POLYGON((49 0, 0 97, 0 2, 49 0))")]
            )
            .is_none()
        );
        assert!(started.elapsed().as_secs() < 5);
        // A box one 1e-300th as high as it is wide.
        let started = std::time::Instant::now();
        let thin = format!("MULTIPOINT(1 0.{}3, 0 0, 0 0)", "0".repeat(299));
        assert!(call(&st("ST_LargestEmptyCircle"), &[wkt(&thin)]).is_some());
        assert!(started.elapsed().as_secs() < 5);
        // Coordinates TWKB has no integers for.
        let huge = format!("MULTIPOINT((-1{} 0), (0 0))", "0".repeat(30));
        assert!(call(&st("ST_AsText"), &[wkt(&huge)]).is_some());
        assert!(call(&st("ST_AsTWKB"), &[wkt(&huge)]).is_none());
        assert!(call(&st("ST_AsTWKB"), &[wkt("POINT(1 2)")]).is_some());
        // A precision too large for an integer.
        assert!(
            call(
                &st("ST_QuantizeCoordinates"),
                &[wkt("POINT Z(1 2 3)"), double("1e300")]
            )
            .is_some()
        );
        // Too few arguments.
        assert!(call(&st("ST_Affine"), &[]).is_none());
        // Panics inside the geometry libraries become errors (with no Z/M left behind).
        for (name, args) in [
            (
                "ST_WrapX",
                vec![
                    wkt("LINESTRING ZM(0 0 0 0, 1 1 1 1)"),
                    double("NaN"),
                    double("1e9"),
                ],
            ),
            (
                "ST_AsMVTGeom",
                vec![
                    wkt("POLYGON((0 0, 0 0, 0 0, 0 0))"),
                    wkt("LINESTRING ZM(0 0 0 0, 1 1 1 1)"),
                    double("INF"),
                ],
            ),
        ] {
            let _ = call(&st(name), &args);
        }
        // The thread still answers normally afterwards.
        assert_eq!(
            val(call(&st("ST_Envelope"), &[wkt("LINESTRING(0 0, 1 1)")])),
            "POLYGON((1 0,1 1,0 1,0 0,1 0))"
        );
    }

    #[test]
    fn relations() {
        let poly = wkt("POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))");
        let inside = wkt("POINT(5 5)");
        let outside = wkt("POINT(50 50)");
        assert_eq!(
            val(call(
                &format!("{GEOF}sfContains"),
                &[poly.clone(), inside.clone()]
            )),
            "true"
        );
        assert_eq!(
            val(call(
                &format!("{GEOF}sfWithin"),
                &[inside.clone(), poly.clone()]
            )),
            "true"
        );
        assert_eq!(
            val(call(
                &format!("{GEOF}sfIntersects"),
                &[poly.clone(), outside.clone()]
            )),
            "false"
        );
        assert_eq!(
            val(call(&format!("{GEOF}sfDisjoint"), &[poly.clone(), outside])),
            "true"
        );
        assert_eq!(
            val(call(
                &format!("{GEOF}relate"),
                &[poly, inside, Literal::from("T*****FF*").into()]
            )),
            "true"
        );
    }

    #[test]
    fn geodesic_distance_and_length() {
        // One degree of latitude is about 111 km.
        let d = f(call(
            &format!("{GEOF}distance"),
            &[
                wkt("POINT(10 59)"),
                wkt("POINT(10 60)"),
                NamedNode::new_unchecked(format!("{UOM}metre")).into(),
            ],
        ));
        assert!((d - 111_000.0).abs() < 1_000.0, "{d}");
        let l = f(call(
            &format!("{GEOF}metricLength"),
            &[wkt("LINESTRING(10 59, 10 60)")],
        ));
        assert!((l - d).abs() < 1.0);
        // Point to line, metric through the local projection.
        let pl = f(call(
            &format!("{GEOF}distance"),
            &[wkt("POINT(10.01 59.5)"), wkt("LINESTRING(10 59, 10 60)")],
        ));
        assert!((pl - 566.0).abs() < 10.0, "{pl}");
    }

    /// GeoSPARQL 1.1's measures with a unit (#786) answer on a projected CRS and on CRS84 as
    /// their `metric*` forms do, in kilometres too; a unit they cannot convert to is unbound.
    #[test]
    fn measures_with_a_unit_answer_on_projected_and_geographic_crss() {
        let unit = |u: &str| Term::from(NamedNode::new_unchecked(format!("{UOM}{u}")));
        let g = |name: &str| format!("{GEOF}{name}");
        let utm = "<http://www.opengis.net/def/crs/EPSG/0/25832> ";
        let crs84 = "<http://www.opengis.net/def/crs/OGC/1.3/CRS84> ";
        for crs in [utm, crs84] {
            let (line, square, point) = if crs == utm {
                (
                    wkt(&format!(
                        "{crs}LINESTRING(597000 6643000, 597100 6643000, 597100 6643100)"
                    )),
                    wkt(&format!(
                        "{crs}POLYGON((597000 6643000, 597100 6643000, 597100 6643100, 597000 6643100, 597000 6643000))"
                    )),
                    wkt(&format!("{crs}POINT(597000 6643000)")),
                )
            } else {
                (
                    wkt(&format!(
                        "{crs}LINESTRING(10.7 59.9, 10.702 59.9, 10.702 59.901)"
                    )),
                    wkt(&format!(
                        "{crs}POLYGON((10.7 59.9, 10.702 59.9, 10.702 59.901, 10.7 59.901, 10.7 59.9))"
                    )),
                    wkt(&format!("{crs}POINT(10.7 59.9)")),
                )
            };
            let close = |a: f64, b: f64| (a - b).abs() <= b.abs() * 1e-9 + 1e-9;
            let cases = [
                (
                    "length",
                    "metricLength",
                    &line,
                    ["metre", "kilometre"],
                    1000.0,
                ),
                (
                    "perimeter",
                    "metricPerimeter",
                    &square,
                    ["metre", "kilometre"],
                    1000.0,
                ),
                (
                    "area",
                    "metricArea",
                    &square,
                    ["squareMetre", "squareKilometre"],
                    1e6,
                ),
                ("area", "metricArea", &square, ["metre", "kilometre"], 1e6),
                ("size", "metricSize", &line, ["metre", "kilometre"], 1000.0),
                (
                    "size",
                    "metricSize",
                    &square,
                    ["squareMetre", "squareKilometre"],
                    1e6,
                ),
            ];
            for (name, metric, geometry, [base, large], factor) in cases {
                let want = f(call(&g(metric), std::slice::from_ref(geometry)));
                assert!(want > 0.0, "{crs}{name}");
                let at = format!("{crs}{name} {base}");
                assert!(
                    close(f(call(&g(name), std::slice::from_ref(geometry))), want),
                    "{at}"
                );
                assert!(
                    close(f(call(&g(name), &[geometry.clone(), unit(base)])), want),
                    "{at}"
                );
                assert!(
                    close(
                        f(call(&g(name), &[geometry.clone(), unit(large)])),
                        want / factor
                    ),
                    "{at}"
                );
                assert_eq!(
                    call(&g(name), &[geometry.clone(), unit("radian")]),
                    None,
                    "{at}"
                );
            }
            if crs == utm {
                // The issue's example: 200 m.
                assert!(close(
                    f(call(&g("length"), &[line.clone(), unit("metre")])),
                    200.0
                ));
                assert!(close(
                    f(call(&g("area"), &[square.clone(), unit("squareMetre")])),
                    10_000.0
                ));
            }
            assert!(close(
                f(call(&g("size"), &[point.clone(), unit("metre")])),
                0.0
            ));
            // Distance and buffer took a unit already, on both CRSs.
            let d = f(call(
                &g("distance"),
                &[point.clone(), line.clone(), unit("metre")],
            ));
            assert!(d.abs() < 1e-6, "{crs}{d}");
            assert!(
                call(
                    &g("buffer"),
                    &[point.clone(), Literal::from(10.0).into(), unit("metre")]
                )
                .is_some(),
                "{crs}"
            );
            assert_eq!(
                call(
                    &g("distance"),
                    &[point.clone(), line.clone(), unit("radian")]
                ),
                None
            );
        }
    }

    /// Web Mercator's unit is a metre at the equator only: the measures in metres are taken
    /// on the ground, whichever geometry comes first (#1795).
    #[test]
    fn web_mercator_measures_are_metres_on_the_ground() {
        let merc = "<http://www.opengis.net/def/crs/EPSG/0/3857> ";
        let metre: Term = NamedNode::new_unchecked(format!("{UOM}metre")).into();
        let g = |name: &str, args: &[Term]| f(call(&format!("{GEOF}{name}"), args));
        let (m, c) = (
            wkt(&format!("{merc}POINT(523258.3 6602940.6)")),
            wkt("POINT(4.7005 50.8814)"),
        );
        // The reference is pyproj's Geod(ellps="WGS84").inv.
        for (a, b) in [(&m, &c), (&c, &m)] {
            let d = g("distance", &[a.clone(), b.clone(), metre.clone()]);
            assert!((d - 1638.5).abs() < 0.1, "{d}");
        }
        // The same in Web Mercator on both sides, and with one in Lambert 72.
        let to = |g: &Term, code: u32| {
            let crs =
                NamedNode::new_unchecked(format!("http://www.opengis.net/def/crs/EPSG/0/{code}"));
            call(&format!("{GEOF}transform"), &[g.clone(), crs.into()]).expect("transform")
        };
        for other in [to(&c, 3857), to(&c, 31370)] {
            let d = g("distance", &[m.clone(), other, metre.clone()]);
            assert!((d - 1638.5).abs() < 0.1, "{d}");
        }
        // Lengths, areas and perimeters are those of the geometry in CRS84.
        let line = wkt("LINESTRING(4.70 50.88, 4.705 50.885, 4.71 50.88)");
        let area = wkt("POLYGON((4.70 50.88, 4.71 50.88, 4.71 50.89, 4.70 50.89, 4.70 50.88))");
        for (name, shape) in [
            ("metricLength", &line),
            ("length", &line),
            ("metricArea", &area),
            ("metricPerimeter", &area),
            ("metricSize", &area),
        ] {
            let (there, here) = (
                g(name, &[to(shape, 3857)]),
                g(name, std::slice::from_ref(shape)),
            );
            assert!((there - here).abs() < here * 1e-6, "{name}: {there} {here}");
        }
        // A buffer of 100 m reaches 100 m: 158 units there.
        let buffered = call(
            &format!("{GEOF}buffer"),
            &[m.clone(), Literal::from(100.0).into(), metre],
        );
        let b = parse_wkt_literal(&buffered.expect("buffer")).expect("wkt");
        assert!(is_measured_on_the_ground(&b.crs));
        let r = b.geometry.bounding_rect().expect("box");
        assert!((r.width() / 2.0 - 158.3).abs() < 0.5, "{}", r.width());
        // ST_Distance and ST_Length stay in the plane, as in PostGIS.
        let planar = f(call(&format!("{ST}ST_Distance"), &[m, to(&c, 3857)]));
        assert!((planar - 2599.1).abs() < 0.1, "{planar}");
    }

    /// The other Mercators and equidistant cylindrical are measured on the ground too (#2054).
    #[test]
    fn world_cylindrical_measures_are_metres_on_the_ground() {
        let metre: Term = NamedNode::new_unchecked(format!("{UOM}metre")).into();
        let g = |name: &str, args: &[Term]| f(call(&format!("{GEOF}{name}"), args));
        let to = |g: &Term, code: u32| {
            let crs =
                NamedNode::new_unchecked(format!("http://www.opengis.net/def/crs/EPSG/0/{code}"));
            call(&format!("{GEOF}transform"), &[g.clone(), crs.into()]).expect("transform")
        };
        let (a, b) = (wkt("POINT(4.7005 50.8814)"), wkt("POINT(4.7235 50.8840)"));
        let line = wkt("LINESTRING(4.70 50.88, 4.705 50.885, 4.71 50.88)");
        let area = wkt("POLYGON((4.70 50.88, 4.71 50.88, 4.71 50.89, 4.70 50.89, 4.70 50.88))");
        // World Mercator and PDC Mercator, those with a scale, a false origin or another
        // datum, and equidistant cylindrical on the ellipsoid and on a sphere.
        // The equal-area ones of the world (#2262).
        for code in [3395, 3832, 3994, 5641, 3388, 4087, 4088, 6933, 3410, 8857] {
            let (pa, pb) = (to(&a, code), to(&b, code));
            // pyproj's Geod(ellps="WGS84").inv.
            for (x, y) in [(&pa, &pb), (&pa, &b), (&a, &pb), (&pb, &a)] {
                let d = g("distance", &[x.clone(), y.clone(), metre.clone()]);
                assert!((d - 1644.254).abs() < 0.01, "{code}: {d}");
            }
            for (name, shape) in [
                ("metricLength", &line),
                ("metricArea", &area),
                ("metricPerimeter", &area),
            ] {
                let there = g(name, &[to(shape, code)]);
                let here = g(name, std::slice::from_ref(shape));
                assert!(
                    (there - here).abs() < here * 1e-5,
                    "{code} {name}: {there} {here}"
                );
            }
            let grown = call(
                &format!("{GEOF}buffer"),
                &[pa.clone(), Literal::from(100.0).into(), metre.clone()],
            );
            let grown = grown.expect("buffer");
            for (p, inside) in [
                ("POINT(4.7019 50.8814)", true),
                ("POINT(4.7020 50.8814)", false),
            ] {
                // 98.5 and 105.6 m to the east.
                let holds = call(&format!("{GEOF}sfIntersects"), &[grown.clone(), wkt(p)]);
                assert_eq!(holds, Some(Literal::from(inside).into()), "{code} {p}");
            }
        }
        // Across the antimeridian in the Mercator of the Pacific: 222.6 km along the equator.
        let across =
            wkt("<http://www.opengis.net/def/crs/EPSG/0/3832> LINESTRING(3228265 0, 3450904 0)");
        let long = g("metricLength", std::slice::from_ref(&across));
        assert!((long - 222_639.0).abs() < 1.0, "{long}");
        let halfway = wkt("<http://www.opengis.net/def/crs/EPSG/0/3832> POINT(3339585 0)");
        let d = g("distance", &[across, halfway, metre]);
        assert!(d < 0.01, "{d}");
        // Lambert conic and national grids stay in their plane.
        for code in [3034, 31370, 2154] {
            assert!(!is_measured_on_the_ground(&Crs::Other(format!(
                "http://www.opengis.net/def/crs/EPSG/0/{code}"
            ))));
        }
    }

    #[test]
    fn projected_distances_are_in_metres_whatever_the_crs_unit() {
        // EPSG:2263 (NAD83 / New York Long Island) is in US survey feet. Reference: PROJ 9
        // (pyproj), both points converted to EPSG:32118, the same projection in metres.
        let ny = "<http://www.opengis.net/def/crs/EPSG/0/2263> ";
        let (a, b) = (
            wkt(&format!("{ny}POINT(985000 200000)")),
            wkt(&format!("{ny}POINT(1020000 215000)")),
        );
        let unit = |u: &str| Term::from(NamedNode::new_unchecked(format!("{UOM}{u}")));
        let distance = format!("{GEOF}distance");
        let proj = 11_606.461_426_259_448;
        let m = f(call(&distance, &[a.clone(), b.clone(), unit("metre")]));
        assert!((m - proj).abs() < proj * 1e-6, "{m}");
        let km = f(call(&distance, &[a.clone(), b.clone(), unit("kilometre")]));
        assert!((km * 1000.0 - proj).abs() < proj * 1e-6, "{km}");
        assert!((f(call(&distance, &[a.clone(), b.clone()])) - m).abs() < 1e-9);
        // ST_DistanceSphere gives the same metres.
        let sphere = f(call(
            &format!("{ST}ST_DistanceSphere"),
            &[a.clone(), b.clone()],
        ));
        assert!((sphere - m).abs() < 1e-9);
        // ST_Distance stays in the CRS's own unit, as PostGIS gives it.
        let planar = f(call(&format!("{ST}ST_Distance"), &[a.clone(), b]));
        assert!(
            (planar * 1200.0 / 3937.0 - proj).abs() < proj * 1e-6,
            "{planar}"
        );
        // A metric buffer of 100 m is 328 US feet wide.
        let buffered = call(
            &format!("{GEOF}buffer"),
            &[a, Literal::from(100.0).into(), unit("metre")],
        );
        let g = crate::literal::parse_wkt_literal(&buffered.expect("buffer")).expect("wkt");
        let r = g.geometry.bounding_rect().expect("box");
        assert!(
            (r.width() / 2.0 * 1200.0 / 3937.0 - 100.0).abs() < 0.01,
            "{}",
            r.width()
        );
        // A metre CRS is unchanged.
        let gb = "<http://www.opengis.net/def/crs/EPSG/0/27700> ";
        let m = f(call(
            &distance,
            &[
                wkt(&format!("{gb}POINT(0 0)")),
                wkt(&format!("{gb}POINT(3 4)")),
            ],
        ));
        assert_eq!(m, 5.0);
        // A CRS whose unit is not known gives no distance, not a number called metres.
        let other = "<http://example.org/crs/mine> ";
        assert_eq!(
            call(
                &distance,
                &[
                    wkt(&format!("{other}POINT(0 0)")),
                    wkt(&format!("{other}POINT(3 4)"))
                ]
            ),
            None
        );
    }

    #[test]
    fn point_to_line_distance_on_the_ellipsoid() {
        // Reference: the line densified to 1 mm steps, nearest vertex by Karney's geodesic.
        let line = [(10.0, 60.0), (10.003, 60.0004)];
        let reference = |p: (f64, f64)| {
            let n = 400_000;
            (0..=n)
                .map(|i| {
                    let t = f64::from(i) / f64::from(n);
                    let q = Point::new(
                        line[0].0 + (line[1].0 - line[0].0) * t,
                        line[0].1 + (line[1].1 - line[0].1) * t,
                    );
                    Geodesic.distance(Point::new(p.0, p.1), q)
                })
                .fold(f64::INFINITY, f64::min)
        };
        let l = wkt("LINESTRING(10 60, 10.003 60.0004)");
        for p in [
            (10.0015, 60.00038),
            (10.001, 60.0001),
            (10.0012, 60.0009),
            (10.0035, 60.0),
        ] {
            let d = f(call(
                &format!("{GEOF}distance"),
                &[wkt(&format!("POINT({} {})", p.0, p.1)), l.clone()],
            ));
            let r = reference(p);
            assert!((d - r).abs() < 0.002, "{p:?}: {d} vs {r}");
        }
    }

    #[test]
    fn line_to_line_distance_far_from_the_box_centre() {
        // A track along the meridian of 10°E from 59.5° to 60.5°N, and lines that come
        // within a few metres of it near 60.45°N, half a degree from the middle of the
        // boxes, where the tangent plane there is off by about 1.4 % (#350). Reference: the
        // vertex near the track to the meridian, by Karney's geodesic at 1e-8° steps.
        let track = wkt("LINESTRING(10 59.5, 10 60, 10 60.5)");
        let reference = |p: (f64, f64)| {
            (-20_000..=20_000)
                .map(|i| {
                    let q = Point::new(10.0, p.1 + f64::from(i) * 1e-8);
                    Geodesic.distance(Point::new(p.0, p.1), q)
                })
                .fold(f64::INFINITY, f64::min)
        };
        for (east, metres) in [(1.0, 5.0), (-1.0, 4.9), (1.0, 120.0)] {
            // Degrees of longitude for `metres` at 60.45°N.
            let dx = east * metres / metres_per_degree(60.45).1;
            let p = (10.0 + dx, 60.45);
            let line = wkt(&format!(
                "LINESTRING({} 59.5, {} {}, {} 60.46)",
                10.0 + east * 0.3,
                p.0,
                p.1,
                p.0 + east * 0.001
            ));
            let d = f(call(
                &format!("{GEOF}distance"),
                &[track.clone(), line.clone()],
            ));
            let r = reference(p);
            assert!((d - r).abs() < 0.002, "{p:?}: {d} vs {r}");
            let swapped = f(call(&format!("{GEOF}distance"), &[line, track.clone()]));
            assert!((swapped - r).abs() < 0.002, "{p:?}: {swapped} vs {r}");
        }
        // Crossing lines are at 0.
        let cross = wkt("LINESTRING(9.9 60.2, 10.1 60.21)");
        assert_eq!(f(call(&format!("{GEOF}distance"), &[track, cross])), 0.0);
    }

    #[test]
    fn polygon_distances_far_from_the_box_centre() {
        // As above, with the track as the east edge of a polygon and the other side a
        // triangle with a vertex near it.
        let area = wkt("POLYGON((9.9 59.5, 10 59.5, 10 60.5, 9.9 60.5, 9.9 59.5))");
        let reference = |p: (f64, f64)| {
            (-20_000..=20_000)
                .map(|i| {
                    let q = Point::new(10.0, p.1 + f64::from(i) * 1e-8);
                    Geodesic.distance(Point::new(p.0, p.1), q)
                })
                .fold(f64::INFINITY, f64::min)
        };
        let dx = 5.0 / metres_per_degree(60.45).1;
        let p = (10.0 + dx, 60.45);
        let triangle = wkt(&format!(
            "POLYGON(({x} {y}, {e} 59.5, {e} 60.46, {x} {y}))",
            x = p.0,
            y = p.1,
            e = p.0 + 0.3
        ));
        let r = reference(p);
        for (a, b) in [(&area, &triangle), (&triangle, &area)] {
            let d = f(call(&format!("{GEOF}distance"), &[a.clone(), b.clone()]));
            assert!((d - r).abs() < 0.002, "{d} vs {r}");
        }
        // A line inside a polygon, or crossing its edge, is at 0; a polygon in a hole of
        // another is at the distance to the hole's ring (about 5.5 km: 0.05° at the equator).
        let dist = |a: &str, b: &str| f(call(&format!("{GEOF}distance"), &[wkt(a), wkt(b)]));
        assert_eq!(
            dist(
                "POLYGON((0 0, 1 0, 1 1, 0 1, 0 0))",
                "LINESTRING(0.2 0.2, 0.3 0.3)"
            ),
            0.0
        );
        assert_eq!(
            dist(
                "POLYGON((0 0, 1 0, 1 1, 0 1, 0 0))",
                "LINESTRING(0.5 0.5, 2 2)"
            ),
            0.0
        );
        let holed =
            "POLYGON((0 0, 1 0, 1 1, 0 1, 0 0), (0.4 0.4, 0.6 0.4, 0.6 0.6, 0.4 0.6, 0.4 0.4))";
        let d = dist(
            holed,
            "POLYGON((0.45 0.45, 0.55 0.45, 0.55 0.55, 0.45 0.55, 0.45 0.45))",
        );
        assert!((d - 5_528.0).abs() < 30.0, "{d}");
        assert_eq!(
            dist(holed, "POLYGON((0.1 0.1, 0.2 0.1, 0.2 0.2, 0.1 0.1))"),
            0.0
        );
        // A multi-part geometry with one part far outside an area and one inside it, or in a
        // hole of it.
        let area =
            "POLYGON((0 0, 1 0, 1 1, 0 1, 0 0), (0.6 0.6, 0.9 0.6, 0.9 0.9, 0.6 0.9, 0.6 0.6))";
        for other in [
            "MULTIPOLYGON(((5 5, 6 5, 6 6, 5 5)), ((0.2 0.2, 0.3 0.2, 0.3 0.3, 0.2 0.2)))",
            "MULTILINESTRING((5 5, 6 6), (0.2 0.2, 0.3 0.3))",
            "GEOMETRYCOLLECTION(LINESTRING(5 5, 6 6), POLYGON((0.2 0.2, 0.3 0.2, 0.3 0.3, 0.2 0.2)))",
        ] {
            assert_eq!(dist(area, other), 0.0, "{other}");
            assert_eq!(dist(other, area), 0.0, "{other}");
            let in_hole = other.replace("0.2", "0.7").replace("0.3", "0.8");
            let d = dist(area, &in_hole);
            assert!((d - 11_119.0).abs() < 100.0, "{in_hole}: {d}");
            assert_eq!(d, dist(&in_hole, area), "{in_hole}");
        }
        // Collections with points are measured in the plane, as before.
        let d = dist(
            "GEOMETRYCOLLECTION(POINT(0 0), LINESTRING(0 0, 0 1))",
            "LINESTRING(0.001 0, 0.001 1)",
        );
        assert!((d - 111.3).abs() < 1.0, "{d}");
    }

    #[test]
    fn short_segment_length_matches_karney() {
        for (a, b) in [
            ((10.0, 60.0), (10.01, 60.005)),
            ((-3.0, 40.0), (-2.99, 40.01)),
            ((25.0, 70.0), (25.0, 70.015)),
        ] {
            let fast = segment_length(Coord { x: a.0, y: a.1 }, Coord { x: b.0, y: b.1 });
            let exact = Geodesic.distance(Point::new(a.0, a.1), Point::new(b.0, b.1));
            assert!((fast - exact).abs() / exact < 1e-6, "{fast} vs {exact}");
        }
    }

    #[test]
    fn linear_referencing() {
        let line = wkt("LINESTRING(0 0, 10 0, 10 10)");
        assert_eq!(
            f(call(
                &format!("{ST}ST_LineLocatePoint"),
                &[line.clone(), wkt("POINT(10 0)")]
            )),
            0.5
        );
        assert_eq!(
            f(call(
                &format!("{ST}ST_LineLocatePoint"),
                &[line.clone(), wkt("POINT(5 3)")]
            )),
            0.25
        );
        assert_eq!(
            val(call(
                &format!("{ST}ST_LineInterpolatePoint"),
                &[line.clone(), Literal::from(0.75).into()]
            )),
            "POINT(10 5)"
        );
        assert_eq!(
            val(call(
                &format!("{ST}ST_LineSubstring"),
                &[line, Literal::from(0.25).into(), Literal::from(0.75).into()]
            )),
            "LINESTRING(5 0,10 0,10 5)"
        );
    }

    #[test]
    fn metre_buffer_on_geographic() {
        let b = call(
            &format!("{GEOF}buffer"),
            &[wkt("POINT(10 60)"), Literal::from(1000.0).into()],
        )
        .unwrap();
        let area = f(call(&format!("{GEOF}metricArea"), &[b]));
        let expected = std::f64::consts::PI * 1000.0 * 1000.0;
        assert!((area - expected).abs() / expected < 0.02, "{area}");
    }

    /// The buffer's edge is at its distance by `geof:distance` (#1797): lines north-south,
    /// east-west and slanted, near the equator and near the pole, over the antimeridian, and
    /// one edge of 300 km.
    #[test]
    fn a_metre_buffer_is_as_wide_as_the_distance_says() {
        for (line, r) in [
            (
                "LINESTRING(4.0 50.80, 4.1 50.82, 4.2 50.90, 4.3 50.91, 4.45 51.0)",
                500.0,
            ),
            ("LINESTRING(4 50, 4 55)", 500.0),
            ("LINESTRING(2 60, 7 60)", 500.0),
            ("LINESTRING(2 60, 7 60)", 20_000.0),
            ("LINESTRING(30 0.2, 31 -0.3)", 5.0),
            ("LINESTRING(20 80, 21 80.5, 22 80)", 1000.0),
            ("LINESTRING(179.9 -40, 180.2 -40.1)", 2000.0),
            ("POLYGON((4 50, 5 50, 5 51, 4 51, 4 50))", 1000.0),
        ] {
            let b = call(
                &format!("{GEOF}buffer"),
                &[wkt(line), Literal::from(r).into()],
            )
            .unwrap();
            let shape = geom(&b).unwrap();
            let Geometry::Polygon(p) = &shape.geometry else {
                panic!("{line}: {b}")
            };
            let source = geom(&wkt(line)).unwrap();
            let mut worst = (f64::MAX, 0f64);
            for c in &p.exterior().0 {
                let at = Geom {
                    geometry: Geometry::Point(Point(*c)),
                    crs: source.crs.clone(),
                    zm: None,
                    surface: None,
                    prepared: Default::default(),
                };
                let d = metric_distance(&at, &source).unwrap();
                worst = (worst.0.min(d / r), worst.1.max(d / r));
            }
            assert!(
                worst.0 >= 0.999 && worst.1 <= 1.001,
                "{line}: {worst:?} of {r}"
            );
        }
        // Points around a line are in its buffer when they are within its distance, but for
        // the slivers between the round ends and the chords that draw them.
        let line = wkt("LINESTRING(4.0 50.80, 4.1 50.82, 4.2 50.90, 4.3 50.91, 4.45 51.0)");
        let args = [line.clone(), Literal::from(500.0).into()];
        let buffer = call(&format!("{GEOF}buffer"), &args).unwrap();
        let mut inside = 0;
        for i in 0..10_000 {
            let (x, y) = (
                3.98 + f64::from(i % 100) * 0.005,
                50.78 + f64::from(i / 100) * 0.0024,
            );
            let p = wkt(&format!("POINT({x} {y})"));
            let d = f(call(&format!("{GEOF}distance"), &[p.clone(), line.clone()]));
            let within = val(call(&format!("{GEOF}sfWithin"), &[p, buffer.clone()])) == "true";
            inside += i32::from(within);
            assert!(
                within == (d < 500.0) || (!within && d > 497.0),
                "{x} {y}: {d}"
            );
        }
        assert!(inside > 400, "{inside}");
        // Two parts stay two, and a buffer of the whole globe's width still has a value.
        for (g, start) in [
            ("MULTIPOINT((4 50), (5 50))", "MULTIPOLYGON"),
            ("MULTIPOINT((4 50), (4.001 50))", "POLYGON"),
            ("LINESTRING(-170 10, 170 10)", "POLYGON"),
        ] {
            let b = val(call(
                &format!("{GEOF}buffer"),
                &[wkt(g), Literal::from(300.0).into()],
            ));
            assert!(b.starts_with(start), "{b}");
        }
    }

    #[test]
    fn crs_mismatch_is_an_error() {
        // A CRS with no transformation here, and the PostGIS forms: an error, as before.
        let a = wkt("<http://example.com/crs/local> POINT(1 1)");
        assert!(call(&format!("{GEOF}sfIntersects"), &[a, wkt("POINT(1 1)")]).is_none());
        let a = wkt("<http://www.opengis.net/def/crs/EPSG/0/25833> POINT(1 1)");
        for f in [
            "ST_Intersects",
            "ST_Distance",
            "ST_DistanceSphere",
            "ST_Union",
        ] {
            assert!(
                call(&format!("{ST}{f}"), &[a.clone(), wkt("POINT(1 1)")]).is_none(),
                "{f}"
            );
        }
    }

    /// GeoSPARQL functions of two geometries in different CRSs compute in the first one's
    /// (#525, GeoSPARQL 1.1: "in the spatial reference system of geom1"), as with the second
    /// transformed by `geof:transform`.
    #[test]
    fn geosparql_functions_compute_in_the_first_geometry_s_crs() {
        let lambert = "<http://www.opengis.net/def/crs/EPSG/0/31370>";
        // Brussels' Grand-Place in Lambert 72, and a box around it in CRS84.
        let point = wkt(&format!("{lambert} POINT(149000 170000)"));
        let area = wkt("POLYGON((4.30 50.80, 4.40 50.80, 4.40 50.90, 4.30 50.90, 4.30 50.80))");
        let far = wkt("POINT(5.57 50.63)");
        let transformed = |t: &Term| {
            call(
                &format!("{GEOF}transform"),
                &[
                    t.clone(),
                    NamedNode::new_unchecked(lambert[1..lambert.len() - 1].to_owned()).into(),
                ],
            )
            .unwrap()
        };
        let yes = Some(Term::from(Literal::from(true)));
        let no = Some(Term::from(Literal::from(false)));
        assert_eq!(
            call(&format!("{GEOF}sfWithin"), &[point.clone(), area.clone()]),
            yes
        );
        assert_eq!(
            call(&format!("{GEOF}sfContains"), &[area.clone(), point.clone()]),
            yes
        );
        assert_eq!(
            call(
                &format!("{GEOF}sfIntersects"),
                &[point.clone(), far.clone()]
            ),
            no
        );
        assert_eq!(
            call(&format!("{GEOF}ehInside"), &[point.clone(), area.clone()]),
            yes
        );
        assert_eq!(
            call(
                &format!("{GEOF}relate"),
                &[
                    point.clone(),
                    area.clone(),
                    Literal::from("T*F**F***").into()
                ]
            ),
            yes
        );
        // Distances: the same as with the second geometry transformed first.
        for (a, b) in [(&point, &far), (&far, &point)] {
            let (x, y) = if a == &point {
                (a.clone(), transformed(b))
            } else {
                (
                    a.clone(),
                    call(
                        &format!("{GEOF}transform"),
                        &[
                            b.clone(),
                            NamedNode::new_unchecked(
                                "http://www.opengis.net/def/crs/OGC/1.3/CRS84",
                            )
                            .into(),
                        ],
                    )
                    .unwrap(),
                )
            };
            let mixed = call(&format!("{GEOF}distance"), &[a.clone(), b.clone()]).unwrap();
            let explicit = call(&format!("{GEOF}distance"), &[x, y]).unwrap();
            assert_eq!(mixed, explicit);
            let Term::Literal(l) = mixed else { panic!() };
            let metres: f64 = l.value().parse().unwrap();
            // Grand-Place to Liège: about 90 km.
            assert!((85_000.0..95_000.0).contains(&metres), "{metres}");
        }
        // A set operation's answer is in the first geometry's CRS.
        let Some(Term::Literal(u)) = call(
            &format!("{GEOF}intersection"),
            &[point.clone(), area.clone()],
        ) else {
            panic!()
        };
        assert!(u.value().starts_with(lambert), "{}", u.value());
    }
}
