//! The map's facet values of every feature of a collection, kept in memory for a data version
//! (#483): a filter that keeps a few thousand features, such as a new box, then counts each
//! facet's values in one pass over those features, instead of a SPARQL query per facet that
//! names them all (about 900 queries for RINF Atlas's 31 collections, 1 to 7 s on 4 cores;
//! PostGIS answers in about 70 ms). The warm-up makes them, after the unfiltered counts.

use crate::HttpError;
use crate::View;
use crate::admin::Entry;
use crate::ogc::{Collection, DataVersion, Facet};
use geo::{BoundingRect, Rect};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tripletrail::geo::{Geom, parse_wkt_literal_uncached};
use tripletrail::oxigraph::model::{Literal, NamedNode, Term};

const WKT: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";
const SF_INTERSECTS: &str = "http://www.opengis.net/def/function/geosparql/sfIntersects";
/// The most terms one query of [`update`] names in its `VALUES`.
const NAMED_CHUNK: usize = 2_000;
/// The predicates whose change may change what else holds under entailment (#187): a write of
/// one is followed by a whole new index.
const SCHEMA: [&str; 8] = [
    "http://www.w3.org/2000/01/rdf-schema#subClassOf",
    "http://www.w3.org/2000/01/rdf-schema#subPropertyOf",
    "http://www.w3.org/2000/01/rdf-schema#domain",
    "http://www.w3.org/2000/01/rdf-schema#range",
    "http://www.w3.org/2002/07/owl#equivalentClass",
    "http://www.w3.org/2002/07/owl#equivalentProperty",
    "http://www.w3.org/2002/07/owl#inverseOf",
    "http://www.w3.org/2002/07/owl#sameAs",
];

/// The key of the column of the named graphs each feature has a triple in, as its subject
/// (#868): a `graph=` filter tests it as a facet. No facet has it (a key has no NUL).
pub(crate) const GRAPHS: &str = "\0graph";
/// The pattern that binds `?v` to the named graphs of `?f`, as `graph=` reads them.
const GRAPHS_BIND: &str = " GRAPH ?v { ?f ?graphP ?graphO }";

/// A collection's facet values by feature.
pub(crate) struct Index {
    /// The features of the class, by IRI, and their IRIs by position.
    features: HashMap<Arc<str>, u32>,
    pub(crate) names: Vec<Arc<str>>,
    /// The facets whose values were all read, by key, and [`GRAPHS`] when the named graphs of
    /// the features were read (an index of every graph only).
    columns: HashMap<String, Column>,
    /// The box (CRS84) around each feature's geometries, by position, when all of them are in
    /// CRS84 (or EPSG:4326) and were read.
    boxes: Option<Vec<Option<Rect<f64>>>>,
    /// The geometries of the features other than those of one point, by position: those on a
    /// window's edge are tested on them (a point's box is the point). In memory, so a
    /// window is answered from this version's data alone, also after a write (#501).
    shapes: HashMap<u32, Vec<Arc<Geom>>>,
    /// The one geometry a tile draws of each feature, by position, points included (#598): of
    /// the first way and alternative that gives the feature one, the most detailed, as the
    /// tiles and items choose it (#316). Empty when `boxes` is None. A feature that is no
    /// member of the collection (now, after `tts:mostSpecificOnly`), or has no geometry, has
    /// None.
    pub(crate) drawn: Vec<Option<Arc<Geom>>>,
    /// The geodesic length in metres of the lines of each feature's drawn geometry, by
    /// position (#591): its points and polygons add 0. Computed once, when the index is made.
    lengths: Vec<f64>,
    /// The features with more than one geometry on the alternative `drawn` is of, by position:
    /// all of them, most detailed first (then by their WKT), the first being `drawn`'s. A tile
    /// draws the first of these in its window, as its query chose among the rows in the window
    /// (#599), so a track on two sections is drawn in the tiles of each.
    ties: HashMap<u32, Vec<Arc<Geom>>>,
    /// The features whose every geometry has no box, by position: empty, or not to be read
    /// (#2536). The map draws none of them, but the counts take them as features with a
    /// geometry, as the queries do. Empty when `boxes` is None.
    boxless: HashSet<u32>,
    /// Where the boxes are, made on the first tile that asks (#557).
    grid: std::sync::OnceLock<Grid>,
    /// Whether `boxes` is None because their query ran out of time, not because a geometry
    /// is outside CRS84: the index is then worth making again with more time (#643).
    boxes_cut: bool,
    /// The [`signature`] of the collection it was made from: an index of the data before a
    /// write draws the tiles of a collection made again after it only when that one reads the
    /// same (#870).
    signature: String,
}

/// The features whose boxes meet each cell of [`CELL`] degrees, by position, and those
/// whose boxes meet more than [`CELLS_PER_BOX`] of them, apart.
#[derive(Default)]
struct Grid {
    cells: HashMap<(i32, i32), Vec<u32>>,
    large: Vec<u32>,
}

/// A cell of the grid, in degrees: about 2 km, a z15 tile and its buffer meet one to four.
const CELL: f64 = 0.02;
/// A box that meets more cells is kept apart, so a long line does not fill the grid.
const CELLS_PER_BOX: i64 = 256;

fn cells_of(r: &Rect<f64>) -> (i32, i32, i32, i32) {
    let at = |v: f64| {
        (v / CELL)
            .floor()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    };
    (at(r.min().x), at(r.min().y), at(r.max().x), at(r.max().y))
}

fn meet(r: &Rect<f64>, w: &Rect<f64>) -> bool {
    r.min().x <= w.max().x
        && w.min().x <= r.max().x
        && r.min().y <= w.max().y
        && w.min().y <= r.max().y
}

/// An area (CRS84) that features are tested against, with the boxes of its parts.
pub(crate) struct Window {
    area: Arc<Geom>,
    rects: Vec<Rect<f64>>,
}

impl Window {
    /// The window of `wkt` (CRS84 WKT), None when it does not parse.
    pub(crate) fn of(wkt: &str) -> Option<Self> {
        let area = parse_wkt_literal_uncached(
            &Literal::new_typed_literal(wkt, NamedNode::new_unchecked(WKT)).into(),
        )?;
        let rects: Vec<Rect<f64>> = match &area.geometry {
            geo::Geometry::MultiPolygon(m) => {
                m.0.iter().filter_map(|p| p.bounding_rect()).collect()
            }
            g => g.bounding_rect().into_iter().collect(),
        };
        Some(Self { area, rects })
    }
}

/// One facet's values: those of feature `i` are `values[ids[offsets[i]..offsets[i + 1]]]`,
/// each once. A feature that `OPTIONAL` leaves without one has `None`.
struct Column {
    values: Vec<Option<Term>>,
    offsets: Vec<u32>,
    ids: Vec<u32>,
    /// Every literal value is of an XSD numeric datatype: a range is then read here, also when
    /// none of them is a number.
    numeric: bool,
    /// The number each value holds, NaN for one that is none, read when first asked for.
    numbers: std::sync::OnceLock<Vec<f64>>,
    /// Whether a feature has more than one value.
    several: bool,
    /// The sets of values its features have, found when first asked for (#2369).
    sets: std::sync::OnceLock<Sets>,
}

/// The distinct sets of values of a [`Column`], numbered.
struct Sets {
    /// The number of each feature's set; `NO_SET` for a feature without a value.
    of: Vec<u32>,
    /// A feature with each set.
    first: Vec<u32>,
}

/// A feature without a value has no set in [`Sets`].
const NO_SET: u32 = u32::MAX;

/// A values facet as the per-facet query answers it: its values with how many of the features
/// have each, most first (then by their text), the first `up_to` of them.
pub(crate) struct Counted {
    pub(crate) values: Vec<(Option<Term>, u64)>,
}

/// A facet over the features, measured (#591): each value with how many of the features have
/// it and the length in metres of their lines, and the same for the features without a value.
pub(crate) struct Measured {
    pub(crate) values: Vec<(Term, (u64, f64))>,
    pub(crate) missing: (u64, f64),
}

/// A range facet over the features: the lowest and highest number, infinity too, and how many
/// features have a literal value.
pub(crate) struct Span {
    pub(crate) min: Option<f64>,
    pub(crate) max: Option<f64>,
    pub(crate) count: u64,
}

impl Index {
    /// Whether it was made from a collection that reads what `collection` reads (see
    /// [`signature`]).
    pub(crate) fn made_from(&self, collection: &Collection) -> bool {
        self.signature == signature(collection)
    }

    /// The positions of `iris` (the features a filter keeps, each `<iri>` or bare), leaving out
    /// those the index does not have (none, when it was made for the same data).
    pub(crate) fn positions<'a>(&self, iris: impl IntoIterator<Item = &'a str>) -> Vec<u32> {
        let mut out: Vec<u32> = iris
            .into_iter()
            .filter_map(|iri| {
                let iri = iri
                    .strip_prefix('<')
                    .and_then(|i| i.strip_suffix('>'))
                    .unwrap_or(iri);
                self.features.get(iri).copied()
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The values of the facet `key` over the features at `positions`, as the facet query
    /// counts them (`COUNT(DISTINCT ?f)` by value): the `up_to` most frequent, ties by their
    /// text. None when the index does not hold the facet.
    pub(crate) fn values(&self, key: &str, positions: &[u32], up_to: usize) -> Option<Counted> {
        let column = self.columns.get(key)?;
        let mut counts: HashMap<u32, u64> = HashMap::new();
        for &f in positions {
            let (from, to) = column.span(f);
            for &v in &column.ids[from..to] {
                *counts.entry(v).or_default() += 1;
            }
        }
        let mut counted: Vec<(u32, u64)> = counts.into_iter().collect();
        let text = |v: u32| match &column.values[v as usize] {
            Some(Term::BlankNode(b)) => b.as_str().into(),
            Some(t) => crate::numbers::value_text(t).unwrap_or_default(),
            None => "".into(),
        };
        counted.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| text(a.0).cmp(&text(b.0))));
        counted.truncate(up_to);
        Some(Counted {
            values: counted
                .into_iter()
                .map(|(v, n)| (column.values[v as usize].clone(), n))
                .collect(),
        })
    }

    /// The span of the range facet `key` over the features at `positions`, as its query
    /// reads it: `MIN` and `MAX` of its numbers, and `COUNT(DISTINCT ?f)` of its literal values.
    /// None when the index does not hold the facet, or when it finds no number and there may be
    /// dates.
    pub(crate) fn span(&self, key: &str, positions: &[u32]) -> Option<Span> {
        let column = self.columns.get(key)?;
        let numbers = column.numbers();
        let mut out = Span {
            min: None,
            max: None,
            count: 0,
        };
        for &f in positions {
            let (from, to) = column.span(f);
            let mut literal = false;
            for &v in &column.ids[from..to] {
                literal |= matches!(column.values[v as usize], Some(Term::Literal(_)));
                let n = numbers[v as usize];
                if !n.is_nan() {
                    out.min = Some(out.min.map_or(n, |m| m.min(n)));
                    out.max = Some(out.max.map_or(n, |m| m.max(n)));
                }
            }
            out.count += u64::from(literal);
        }
        (column.numeric || out.count == 0 || out.min.is_some()).then_some(out)
    }

    /// The highest number of the facet `key` of each feature at `positions` that has one, as a
    /// tile coloured by it takes it (#590): None when the index does not hold the facet.
    pub(crate) fn maxima(&self, key: &str, positions: &[u32]) -> Option<Vec<f64>> {
        let column = self.columns.get(key)?;
        let numbers = column.numbers();
        let highest = |&f: &u32| {
            let (from, to) = column.span(f);
            // `max` leaves a NaN out.
            column.ids[from..to]
                .iter()
                .map(|&v| numbers[v as usize])
                .fold(f64::NAN, f64::max)
        };
        let highest = positions.iter().map(highest);
        Some(highest.filter(|n| !n.is_nan()).collect())
    }

    /// The features whose geometries meet `window` (CRS84 WKT), read from the boxes and, on
    /// the window's edge, the geometries kept in memory; None without boxes, or with a
    /// geometry in another space.
    pub(crate) fn in_window(&self, window: &str) -> Option<Vec<u32>> {
        let boxes = self.boxes.as_ref()?;
        let window = Window::of(window)?;
        let mut kept = Vec::new();
        for i in 0..boxes.len() as u32 {
            if self.meets(i, &window)? {
                kept.push(i);
            }
        }
        Some(kept)
    }

    /// Whether the feature at `position` has a geometry that meets `window`, as
    /// [`Index::in_window`] keeps it (#868); None without boxes, or when the test cannot be
    /// made.
    pub(crate) fn meets(&self, position: u32, window: &Window) -> Option<bool> {
        let Some(r) = self
            .boxes
            .as_ref()?
            .get(position as usize)
            .copied()
            .flatten()
        else {
            return Some(false);
        };
        let inside = |r: &Rect<f64>, w: &Rect<f64>| {
            w.min().x <= r.min().x
                && r.max().x <= w.max().x
                && w.min().y <= r.min().y
                && r.max().y <= w.max().y
        };
        if window.rects.iter().any(|w| inside(&r, w)) {
            return Some(true);
        }
        if !window.rects.iter().any(|w| meet(&r, w)) {
            return Some(false);
        }
        // On the edge: never a feature of one point, whose box is the point.
        let Some(shapes) = self.shapes.get(&position) else {
            return Some(false);
        };
        let test = tripletrail::geo::geom_predicate(SF_INTERSECTS)?;
        let mut met = false;
        for g in shapes {
            match test(g, &window.area, &[]) {
                Some(v) if v > 0.5 => met = true,
                Some(_) => {}
                None => return None,
            }
        }
        Some(met)
    }

    /// The features with a geometry in the relation of `test` to its area (`area=` of the map,
    /// #879), by position, in order: the candidates from the boxes (those that meet the
    /// area's box, widened by `dist`; every feature for `disjoint`), then the exact test on
    /// each of their geometries, as the filter's SPARQL makes it. `Ok(None)` without boxes, or
    /// when a test cannot be made here; past `deadline`, the `503` of a query's timeout: an
    /// exact distance to a long line can take tens of milliseconds a feature.
    pub(crate) fn related(
        &self,
        test: &crate::area::AreaTest,
        deadline: Option<std::time::Instant>,
    ) -> Result<Option<Vec<u32>>, HttpError> {
        let Some(boxes) = self.boxes.as_ref() else {
            return Ok(None);
        };
        let parse = |wkt: &str| {
            parse_wkt_literal_uncached(
                &Literal::new_typed_literal(wkt, NamedNode::new_unchecked(WKT)).into(),
            )
        };
        let (Some(area), Some(function)) = (
            parse(&test.wkt),
            tripletrail::geo::geom_predicate(&test.function),
        ) else {
            return Ok(None);
        };
        // One test can take too much too. Out of time it has no value, and the query that answers
        // instead times out.
        let memory = tripletrail::store::memory_limit();
        let limits = crate::area::limits(deadline, memory);
        let function = limits.on(function);
        let Some(area_box) = area.geometry.bounding_rect() else {
            return Ok(None);
        };
        let candidates: Vec<u32> = if test.disjoint {
            (0..boxes.len() as u32)
                .filter(|&i| boxes[i as usize].is_some())
                .collect()
        } else {
            let Some(window) = Window::of(&test.window) else {
                return Ok(None);
            };
            let mut found: Vec<u32> = Vec::new();
            for r in &window.rects {
                let Some(near) = self.near(r, usize::MAX) else {
                    return Ok(None);
                };
                found.extend(near);
            }
            found.sort_unstable();
            found.dedup();
            found
        };
        let holds = |g: &Geom| -> Option<bool> {
            let v = function(g, &area, &[])?;
            Some(match test.dist {
                Some(d) => v <= d,
                None => v > 0.5,
            })
        };
        let mut out = Vec::new();
        let mut point;
        for i in candidates {
            if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                return Err(HttpError(503, crate::TIMED_OUT.to_owned()));
            }
            let Some(r) = boxes[i as usize] else {
                continue;
            };
            // Disjoint: a feature whose box misses the area's meets it with none of its
            // geometries.
            if test.disjoint && !meet(&r, &area_box) {
                out.push(i);
                continue;
            }
            // A feature of one point has no shapes: its box is the point.
            let geometries: &[Arc<Geom>] = match self.shapes.get(&i) {
                Some(all) => all,
                None => {
                    let at = r.min();
                    let Some(g) = parse(&format!("POINT({:?} {:?})", at.x, at.y)) else {
                        return Ok(None);
                    };
                    point = [g];
                    &point
                }
            };
            let mut any = false;
            for g in geometries {
                match holds(g) {
                    Some(true) => {
                        any = true;
                        break;
                    }
                    Some(false) => {}
                    None if limits.over_memory() => return Err(crate::area::over_memory(memory)),
                    None => return Ok(None),
                }
            }
            // Disjoint: none of them meets the area (the test is `sfIntersects`).
            if any != test.disjoint {
                out.push(i);
            }
        }
        Ok(Some(out))
    }

    /// The grid of the boxes (#557), made on the first call: empty without boxes.
    fn grid(&self) -> &Grid {
        let boxes: &[Option<Rect<f64>>] = self.boxes.as_deref().unwrap_or(&[]);
        self.grid.get_or_init(|| {
            let mut grid = Grid::default();
            for (i, r) in boxes.iter().enumerate() {
                let Some(r) = r else {
                    continue;
                };
                let (x0, y0, x1, y1) = cells_of(r);
                if (i64::from(x1) - i64::from(x0) + 1) * (i64::from(y1) - i64::from(y0) + 1)
                    > CELLS_PER_BOX
                {
                    grid.large.push(i as u32);
                    continue;
                }
                for x in x0..=x1 {
                    for y in y0..=y1 {
                        grid.cells.entry((x, y)).or_default().push(i as u32);
                    }
                }
            }
            grid.cells.shrink_to_fit();
            grid
        })
    }

    /// The features whose boxes meet `window` (CRS84), by position, in order: None without
    /// boxes, or when more than `limit` do. A tile is drawn from these alone (#557): a
    /// feature's box holds every geometry it has on the collection's ways.
    pub(crate) fn near(&self, window: &Rect<f64>, limit: usize) -> Option<Vec<u32>> {
        let boxes = self.boxes.as_ref()?;
        let at = |i: &u32| boxes.get(*i as usize).copied().flatten();
        let (x0, y0, x1, y1) = cells_of(window);
        let mut out: Vec<u32> = Vec::new();
        if (i64::from(x1) - i64::from(x0) + 1) * (i64::from(y1) - i64::from(y0) + 1) > CELLS_PER_BOX
        {
            // A window of a low zoom: each box.
            for (i, r) in boxes.iter().enumerate() {
                if r.is_some_and(|r| meet(&r, window)) {
                    if out.len() == limit {
                        return None;
                    }
                    out.push(i as u32);
                }
            }
            return Some(out);
        }
        let grid = self.grid();
        let mut seen: HashSet<u32> = HashSet::new();
        let cells = (x0..=x1).flat_map(|x| (y0..=y1).map(move |y| (x, y)));
        let found = cells
            .filter_map(|c| grid.cells.get(&c))
            .flatten()
            .chain(&grid.large);
        for i in found {
            if at(i).is_some_and(|r| meet(&r, window)) && seen.insert(*i) {
                if out.len() == limit {
                    return None;
                }
                out.push(*i);
            }
        }
        out.sort_unstable();
        Some(out)
    }

    /// The values of the facet `key` of the feature at `position` (those bound), or None when
    /// the facet's values were not read (#600).
    pub(crate) fn values_at(&self, key: &str, position: u32) -> Option<Vec<&Term>> {
        let column = self.columns.get(key)?;
        // A feature numbered after the column was read (by the geometries) has none.
        let (from, to) = column.span(position);
        Some(
            column.ids[from..to]
                .iter()
                .filter_map(|&v| column.values[v as usize].as_ref())
                .collect(),
        )
    }

    /// Whether the values of the facet `key` were all read.
    pub(crate) fn has_column(&self, key: &str) -> bool {
        self.columns.contains_key(key)
    }

    /// Whether every values or range facet of `collection` was read.
    pub(crate) fn covers(&self, collection: &Collection) -> bool {
        collection
            .facets
            .iter()
            .all(|f| f.text || self.columns.contains_key(&f.key))
    }

    /// Whether it holds the box of every feature with a geometry (#447): a feature then has
    /// none when [`Index::box_of`] finds none.
    pub(crate) fn has_boxes(&self) -> bool {
        self.boxes.is_some()
    }

    /// The positions of the features the map draws (#591): those with a geometry. Empty
    /// without boxes.
    pub(crate) fn drawn_positions(&self) -> Vec<u32> {
        (0..self.drawn.len() as u32)
            .filter(|&i| self.drawn[i as usize].is_some())
            .collect()
    }

    /// The positions of the features with a geometry (#2536): those the map draws, and those
    /// whose geometry is empty or cannot be read. A filter's counts are over these, as they are
    /// without the index. Empty without boxes.
    pub(crate) fn located_positions(&self) -> Vec<u32> {
        let mut out = self.drawn_positions();
        if !self.boxless.is_empty() {
            out.extend(&self.boxless);
            out.sort_unstable();
        }
        out
    }

    /// Whether the feature at `position` is drawn.
    pub(crate) fn is_drawn(&self, position: u32) -> bool {
        self.drawn
            .get(position as usize)
            .is_some_and(Option::is_some)
    }

    /// The length in metres of the lines of the features at `positions` (#591).
    pub(crate) fn metres(&self, positions: &[u32]) -> f64 {
        positions
            .iter()
            .filter_map(|&i| self.lengths.get(i as usize))
            .sum()
    }

    /// The facet `key` over the features at `positions`, measured (#591): per value, the
    /// features that have it and the length of their lines; and the features without a value,
    /// and the length of theirs. None when the index does not hold the facet.
    pub(crate) fn measured(&self, key: &str, positions: &[u32]) -> Option<Measured> {
        let column = self.columns.get(key)?;
        // By value id: a pass over the features without hashing.
        let mut by_id: Vec<(u64, f64)> = vec![(0, 0.0); column.values.len()];
        let mut missing = (0, 0.0);
        for &f in positions {
            let length = self.lengths.get(f as usize).copied().unwrap_or(0.0);
            let (from, to) = column.span(f);
            let mut any = false;
            for &v in &column.ids[from..to] {
                if column.values[v as usize].is_some() {
                    any = true;
                    let at = &mut by_id[v as usize];
                    at.0 += 1;
                    at.1 += length;
                }
            }
            if !any {
                missing.0 += 1;
                missing.1 += length;
            }
        }
        Some(Measured {
            values: by_id
                .into_iter()
                .enumerate()
                .filter(|(_, n)| n.0 > 0)
                .filter_map(|(v, n)| Some((column.values[v].clone()?, n)))
                .collect(),
            missing,
        })
    }

    /// The sets of values of the facet `key` that the features at `positions` have (#2369), each
    /// with how many have it and, with `lengths`, the length in metres of their lines. Features
    /// without a value are in none. None when the index does not hold the facet.
    #[allow(clippy::type_complexity)]
    pub(crate) fn sets(
        &self,
        key: &str,
        positions: &[u32],
        lengths: bool,
    ) -> Option<Vec<(Vec<&Term>, (u64, f64))>> {
        let column = self.columns.get(key)?;
        let sets = column.sets();
        let mut found: Vec<(u64, f64)> = vec![(0, 0.0); sets.first.len()];
        for &f in positions {
            let set = sets.of.get(f as usize).copied().unwrap_or(NO_SET);
            if let Some(at) = found.get_mut(set as usize) {
                at.0 += 1;
                if lengths {
                    at.1 += self.lengths.get(f as usize).copied().unwrap_or(0.0);
                }
            }
        }
        Some(
            found
                .into_iter()
                .zip(&sets.first)
                .filter(|(n, _)| n.0 > 0)
                .map(|(n, &f)| {
                    let (from, to) = column.span(f);
                    let values = column.ids[from..to]
                        .iter()
                        .filter_map(|&v| column.values[v as usize].as_ref())
                        .collect();
                    (values, n)
                })
                .collect(),
        )
    }

    /// Whether the index holds the facet `key` and no feature has more than one value of it.
    pub(crate) fn one_value_each(&self, key: &str) -> bool {
        self.columns.get(key).is_some_and(|c| !c.several)
    }

    /// Whether the index holds the feature `iri` (bare): one an index of an older data version
    /// lacks was added since (#559).
    pub(crate) fn holds(&self, iri: &str) -> bool {
        self.features.contains_key(iri)
    }

    /// The box (CRS84) around the geometries of the feature `iri` (bare), if it has one.
    pub(crate) fn box_of(&self, iri: &str) -> Option<Rect<f64>> {
        let i = *self.features.get(iri)?;
        self.box_at(i)
    }

    /// The box (CRS84) of the feature at `position`, if it has one.
    pub(crate) fn box_at(&self, position: u32) -> Option<Rect<f64>> {
        *self.boxes.as_ref()?.get(position as usize)?
    }

    /// The geometry a tile draws of the feature at `position` (#598), if the index holds the
    /// geometries and the feature has one.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn drawn_at(&self, position: u32) -> Option<&Arc<Geom>> {
        self.drawn.get(position as usize)?.as_ref()
    }

    /// Whether it holds the geometry each feature draws (#598), so that an unfiltered tile can
    /// be drawn from it (#599).
    pub(crate) fn draws(&self) -> bool {
        self.boxes.is_some()
    }

    /// Whether it lacks the boxes because their query ran out of time (#643): made again
    /// with more time, its collection's tiles are drawn from it rather than read with a query
    /// each.
    pub(crate) fn boxes_cut(&self) -> bool {
        self.boxes.is_none() && self.boxes_cut
    }

    /// The geometry the feature at `position` draws in a tile whose window (CRS84) is
    /// `window` (#599): of its geometries on the alternative it is drawn from, the first (most
    /// detailed) that meets the window, as the tile's query chose it among the rows in the
    /// window. None when none does; `Err` when the test cannot be made.
    ///
    /// A feature whose box lies inside a window that is a rectangle (a tile's) meets it with
    /// every geometry, so the first is drawn without the exact test (#871): at low zooms that
    /// is nearly every feature of the tile, and the test was a third of its time.
    pub(crate) fn drawn_in(&self, position: u32, window: &Geom) -> Result<Option<&Arc<Geom>>, ()> {
        let all: &[Arc<Geom>] = match self.ties.get(&position) {
            Some(all) => all,
            None => match self.drawn.get(position as usize) {
                Some(Some(g)) => std::slice::from_ref(g),
                _ => return Ok(None),
            },
        };
        // The box is of every geometry of the feature (all non-empty and geographic, or the
        // index has no boxes), so of these too.
        if let (Some(b), Some(w)) = (self.box_at(position), rectangle(window))
            && w.min().x <= b.min().x
            && b.max().x <= w.max().x
            && w.min().y <= b.min().y
            && b.max().y <= w.max().y
            && let Some(first) = all.first()
        {
            return Ok(Some(first));
        }
        let test = tripletrail::geo::geom_predicate(SF_INTERSECTS).ok_or(())?;
        for g in all {
            match test(g, window, &[]) {
                Some(v) if v > 0.5 => return Ok(Some(g)),
                Some(_) => {}
                None => return Err(()),
            }
        }
        Ok(None)
    }

    /// The IRI of the feature at `position`, bare.
    pub(crate) fn iri(&self, position: u32) -> &Arc<str> {
        &self.names[position as usize]
    }

    /// The IRI of the feature at `position`, as SPARQL (`<iri>`).
    pub(crate) fn name(&self, position: u32) -> String {
        format!("<{}>", self.names[position as usize])
    }

    /// Bytes it holds, roughly.
    pub(crate) fn bytes(&self) -> usize {
        let features: usize = self.names.iter().map(|k| k.len() + 64).sum::<usize>()
            + self
                .boxes
                .as_ref()
                .map_or(0, |b| b.len() * size_of::<Option<Rect<f64>>>());
        let columns: usize = self
            .columns
            .iter()
            .map(|(k, c)| {
                k.capacity()
                    + 4 * (c.offsets.capacity() + c.ids.capacity())
                    + 8 * c.numbers.get().map_or(0, Vec::capacity)
                    + c.sets
                        .get()
                        .map_or(0, |s| 4 * (s.of.capacity() + s.first.capacity()))
                    + c.values.capacity() * size_of::<Option<Term>>()
                    + c.values
                        .iter()
                        .map(|v| match v {
                            Some(Term::NamedNode(n)) => n.as_str().len(),
                            Some(Term::Literal(l)) => l.value().len() + 16,
                            _ => 0,
                        })
                        .sum::<usize>()
            })
            .sum();
        use geo::CoordsIter;
        // A geometry that several features share (#863) is held, and counted, once; each
        // feature holds a pointer to it.
        let mut seen: HashSet<*const Geom> = HashSet::new();
        let shapes: usize = self
            .shapes
            .values()
            .map(|v| {
                32 + v.capacity() * size_of::<Arc<Geom>>()
                    + v.iter()
                        .filter(|g| seen.insert(Arc::as_ptr(g)))
                        .map(|g| 64 + 16 * g.geometry.coords_count())
                        .sum::<usize>()
            })
            .sum();
        // A drawn geometry other than a point is one of `shapes`, counted there.
        let drawn: usize = self.drawn.capacity() * size_of::<Option<Arc<Geom>>>()
            + self
                .drawn
                .iter()
                .flatten()
                .filter(|g| matches!(g.geometry, geo::Geometry::Point(_)))
                .map(|_| 64 + 16)
                .sum::<usize>();
        // A tie's geometries other than points are in `shapes` too.
        let ties: usize = self
            .ties
            .values()
            .map(|v| 32 + v.capacity() * size_of::<Arc<Geom>>())
            .sum();
        // The grid, once a tile made it (#573): a cell's key and list, and its positions.
        let grid = self.grid.get().map_or(0, |g| {
            g.cells.capacity() * (size_of::<(i32, i32)>() + size_of::<Vec<u32>>() + 8)
                + g.cells.values().map(|v| 4 * v.capacity()).sum::<usize>()
                + 4 * g.large.capacity()
        });
        let lengths = 8 * self.lengths.capacity() + 8 * self.boxless.capacity();
        features + columns + shapes + drawn + ties + grid + lengths
    }
}

impl Column {
    /// The column of `n` features from their (feature, value) pairs.
    fn of(mut pairs: Vec<(u32, u32)>, values: Vec<Option<Term>>, numeric: bool, n: usize) -> Self {
        // The same number written in two ways is one value (#1751). Only values that are close
        // to the same double are written out to tell (#2603).
        let mut near: Vec<(u64, u32)> = values
            .iter()
            .enumerate()
            .filter_map(|(i, v)| Some((crate::numbers::near(v.as_ref()?)?.to_bits(), i as u32)))
            .collect();
        near.sort_unstable();
        let mut close: Vec<u32> = near
            .chunk_by(|a, b| a.0 == b.0)
            .filter(|run| run.len() > 1)
            .flatten()
            .map(|&(_, i)| i)
            .collect();
        close.sort_unstable();
        let mut first: HashMap<String, u32> = HashMap::new();
        let mut same: HashMap<u32, u32> = HashMap::new();
        for i in close {
            let value = values[i as usize].as_ref();
            if let Some(text) = value.and_then(crate::numbers::plain_term) {
                let one = *first.entry(text).or_insert(i);
                if one != i {
                    same.insert(i, one);
                }
            }
        }
        if !same.is_empty() {
            for (_, v) in &mut pairs {
                *v = same.get(v).copied().unwrap_or(*v);
            }
        }
        pairs.sort_unstable();
        pairs.dedup();
        let mut offsets = Vec::with_capacity(n + 1);
        let mut ids = Vec::with_capacity(pairs.len());
        let mut at = 0;
        for f in 0..n as u32 {
            offsets.push(ids.len() as u32);
            while at < pairs.len() && pairs[at].0 == f {
                ids.push(pairs[at].1);
                at += 1;
            }
        }
        offsets.push(ids.len() as u32);
        let several = offsets.windows(2).any(|w| w[1] - w[0] > 1);
        Column {
            values,
            offsets,
            ids,
            numeric,
            numbers: std::sync::OnceLock::new(),
            several,
            sets: std::sync::OnceLock::new(),
        }
    }

    /// The number each of the values holds, as the queries read it; NaN for one that is none.
    fn numbers(&self) -> &[f64] {
        self.numbers.get_or_init(|| {
            let number = |v: &Option<Term>| v.as_ref().and_then(crate::tiles::number);
            let numbers = self.values.iter().map(number);
            numbers.map(|n| n.unwrap_or(f64::NAN)).collect()
        })
    }

    /// Its [`Sets`], found on the first call.
    fn sets(&self) -> &Sets {
        self.sets.get_or_init(|| {
            let n = self.offsets.len().saturating_sub(1);
            let mut numbers: HashMap<&[u32], u32> = HashMap::new();
            let mut out = Sets {
                of: Vec::with_capacity(n),
                first: Vec::new(),
            };
            for f in 0..n as u32 {
                let (from, to) = self.span(f);
                out.of.push(if from == to {
                    NO_SET
                } else {
                    *numbers.entry(&self.ids[from..to]).or_insert_with(|| {
                        out.first.push(f);
                        out.first.len() as u32 - 1
                    })
                });
            }
            out
        })
    }

    fn span(&self, f: u32) -> (usize, usize) {
        let f = f as usize;
        match (self.offsets.get(f), self.offsets.get(f + 1)) {
            (Some(&a), Some(&b)) => (a as usize, b as usize),
            _ => (0, 0),
        }
    }
}

/// The geodesic length in metres of the lines of each geometry (#591).
fn lengths_of(drawn: &[Option<Arc<Geom>>]) -> Vec<f64> {
    drawn
        .iter()
        .map(|g| {
            g.as_ref()
                .map_or(0.0, |g| tripletrail::geo::line_metres(&g.geometry))
        })
        .collect()
}

/// The XSD numeric datatypes, as SPARQL compares them by value.
fn is_numeric(datatype: &str) -> bool {
    const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
    datatype.strip_prefix(XSD).is_some_and(|t| {
        matches!(
            t,
            "integer"
                | "decimal"
                | "double"
                | "float"
                | "int"
                | "long"
                | "short"
                | "byte"
                | "nonNegativeInteger"
                | "positiveInteger"
                | "nonPositiveInteger"
                | "negativeInteger"
                | "unsignedLong"
                | "unsignedInt"
                | "unsignedShort"
                | "unsignedByte"
        )
    })
}

/// Reads the facet values of every feature of `collection`, a query per facet, each within
/// `timeout`. A facet whose query fails (a computed one that times out) is left out: requests
/// count it with its own query.
pub(crate) fn make(
    entry: &Entry,
    collection: &Collection,
    timeout: impl Fn() -> Option<Duration>,
    view: &View,
) -> Result<Index, HttpError> {
    let _building = one_build(entry, &collection.id, &timeout)?;
    #[cfg(test)]
    {
        *MADE.lock().unwrap().entry(entry.id).or_default() += 1;
        let slow = SLOW.lock().unwrap().get(&entry.id).copied();
        if let Some(slow) = slow {
            std::thread::sleep(slow);
        }
    }
    // Under the server's query memory alone, not a request's (#771): the index is kept for
    // every request of the view, and a request's share of memory would fail it on a large
    // collection and have every request make it again.
    // Nor stopped with the request that makes it (#878): it is made for every request of the
    // view, within its own time, and a client that left would only have the next one start it
    // again.
    let _outside = crate::stop::enter(None);
    let view = &View {
        query_memory: None,
        stop: None,
        turns: false,
        ..view.clone()
    };
    // Within what the dataset's facet indexes may hold (#809, #796), less what the others
    // hold: not at all when it did not fit before.
    let limit = budget_for(entry, view, &collection.id)?;
    // The pattern of its features (#448).
    let members = collection.members("?f");
    let mut features = Features::within(&collection.id, limit);
    let mut pairs_of: Vec<(String, Read)> = Vec::new();
    for facet in collection.facets.iter().filter(|f| !f.text) {
        let Some(t) = timeout() else {
            break;
        };
        match read(
            entry,
            &members,
            "",
            &facet.bind("?f", "?v"),
            t,
            view,
            &mut features,
        ) {
            Ok(read) => pairs_of.push((facet.key.clone(), read)),
            Err(e) if features.over => return Err(did_not_fit(entry, view, collection, e)),
            Err(e) if e.1 == crate::TIMED_OUT || facet.select.is_some() => continue,
            Err(e) => return Err(e),
        }
    }
    let boxes_read = match timeout() {
        Some(t) => read_boxes(
            entry,
            &members,
            "",
            &collection.geometry,
            t,
            view,
            &mut features,
        )
        .map_err(|e| {
            if features.over {
                did_not_fit(entry, view, collection, e)
            } else {
                e
            }
        })?,
        None => None,
    };
    let boxes_cut = boxes_read.is_none();
    // The named graphs of each feature, which a tile with `graph=` tests (#868), after the
    // boxes the tiles need first: for a caller who reads every graph only, as a caller who
    // reads some keeps the query.
    if view.fingerprint().is_none()
        && let Some(t) = timeout()
    {
        match read(entry, &members, "", GRAPHS_BIND, t, view, &mut features) {
            Ok(read) => pairs_of.push((GRAPHS.to_owned(), read)),
            Err(e) if features.over => return Err(did_not_fit(entry, view, collection, e)),
            Err(e) if e.1 == crate::TIMED_OUT => {}
            Err(e) => return Err(e),
        }
    }
    let (boxes, shapes, drawn, ties, boxless) = boxes_read.unwrap_or_default();
    let n = features.names.len();
    let columns = pairs_of
        .into_iter()
        .map(|(key, (pairs, values, numeric))| (key, Column::of(pairs, values, numeric, n)))
        .collect();
    let Features { mut ids, names, .. } = features;
    ids.shrink_to_fit();
    Ok(Index {
        features: ids,
        names,
        columns,
        boxes,
        shapes,
        lengths: lengths_of(&drawn),
        drawn,
        ties,
        boxless,
        grid: Default::default(),
        boxes_cut,
        signature: signature(collection),
    })
}

/// The boxes (CRS84) of the features a write changed, before and after it (#596).
pub(crate) type Changed = Vec<Rect<f64>>;

/// Makes the index of `collection` for the data version `now` from `before`, the one made for
/// `from` with the same shapes, re-reading only the features the commits between could have
/// changed (#508): those whose facet or geometry paths reach a subject or object of a quad
/// they added or removed, wherever its graph. A write to one country's graph of RINF then
/// re-reads its few changed features, where [`make`] reads every feature of every collection
/// again (about 160 s on 4 cores). `Ok(None)` when that cannot be known: the store keeps no
/// record of those commits (a load, a commit of more than 65,536 quads, or more than 64
/// commits since), one of them changed a blank node or the schema, a path repeats (`*`,
/// `+`), many of the features changed, or a query ran out of time. [`make`] then reads it
/// whole. A facet whose query failed when `before` was made stays out.
///
/// With the index, the boxes (CRS84) of what the commits changed (#596): the box before and
/// after of each feature read again, so that a kept tile that meets none of them draws the
/// same now. `None` when that is not known: a facet or the boxes were read again whole, or
/// `before` has no boxes.
pub(crate) fn update(
    entry: &Entry,
    collection: &Collection,
    before: &Index,
    from: DataVersion,
    now: DataVersion,
    timeout: impl Fn() -> Option<Duration>,
    view: &View,
) -> Result<Option<(Index, Option<Changed>)>, HttpError> {
    // Under the server's query memory alone, and not stopped with the request, as [`make`]
    // (#771, #878).
    let _outside = crate::stop::enter(None);
    let view = &View {
        query_memory: None,
        stop: None,
        turns: false,
        ..view.clone()
    };
    let tripletrail::store::Dataset::TripleTrail(store) = entry.engine.store() else {
        return Ok(None);
    };
    let _building = one_build(entry, &collection.id, &timeout)?;
    if from.1 != now.1 || from.0 >= now.0 {
        return Ok(None);
    }
    let Some(changed) = store.changed_between(from.0, now.0) else {
        return Ok(None);
    };
    let snapshot = store.snapshot();
    let mut terms: HashMap<u64, Term> = HashMap::new();
    let mut term = |id: u64| -> Option<Term> {
        if let Some(t) = terms.get(&id) {
            return Some(t.clone());
        }
        let t = snapshot.term(tripletrail::store::TermId(id)).ok()?;
        terms.insert(id, t.clone());
        Some(t)
    };
    // The written predicates, the named subjects and objects, and the written quads by
    // predicate (subject and object as N-Triples).
    let mut written: HashSet<String> = HashSet::new();
    let mut touched: HashSet<String> = HashSet::new();
    let mut quads_of: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for [s, p, o] in changed {
        let p = match term(p) {
            Some(Term::NamedNode(n)) if !SCHEMA.contains(&n.as_str()) => n.into_string(),
            _ => return Ok(None),
        };
        let (Some(s), Some(o)) = (term(s), term(o)) else {
            return Ok(None);
        };
        for t in [&s, &o] {
            match t {
                Term::NamedNode(n) => {
                    touched.insert(n.as_str().to_owned());
                }
                Term::Literal(_) => {}
                _ => return Ok(None),
            }
        }
        written.insert(p.clone());
        quads_of
            .entry(p)
            .or_default()
            .push((s.to_string(), o.to_string()));
    }
    let mut touched: Vec<String> = touched.into_iter().collect();
    touched.sort_unstable();
    // A pattern that reads none of the written predicates has the same solutions as before,
    // but for the features whose own quads changed.
    let untouched = |pattern: &str| predicates_of(pattern).is_some_and(|r| r.is_disjoint(&written));
    let members = collection.members("?f");
    // The facets read again for the changed features only, and those read again whole (one
    // whose pattern cannot be followed, see `facet_reach`). For the others, the near ends of
    // the written quads that can hang off a solution, by the way to them from the feature.
    let mut near_ends: HashMap<String, HashSet<String>> = HashMap::new();
    let mut follow = |reaches: Vec<crate::facet_reach::Reach>| {
        for r in reaches {
            // A quad of the feature itself: its subject or object is among the touched.
            let (Some(way), Some(quads)) = (r.way, quads_of.get(&r.predicate)) else {
                continue;
            };
            let ends = near_ends.entry(way).or_default();
            for (s, o) in quads {
                let (near, far) = if r.backwards { (o, s) } else { (s, o) };
                if r.far.as_ref().is_none_or(|f| f == far) {
                    ends.insert(near.clone());
                }
            }
        }
    };
    // Those read again for the changed features by key, with the pattern that binds `?v`.
    let mut partial: Vec<(String, String)> = Vec::new();
    let mut whole: Vec<&Facet> = Vec::new();
    for facet in collection.facets.iter().filter(|f| !f.text) {
        if !before.columns.contains_key(&facet.key) {
            continue;
        }
        let pattern = facet.bind("?f", "?v");
        if untouched(&pattern) {
            partial.push((facet.key.clone(), pattern));
            continue;
        }
        let Some(reaches) = crate::facet_reach::reaches(&pattern, "?f") else {
            whole.push(facet);
            continue;
        };
        follow(reaches);
        partial.push((facet.key.clone(), pattern));
    }
    // The named graphs of a feature change only with a quad of its own, whose subject it is
    // (#868): among the touched.
    if before.columns.contains_key(GRAPHS) {
        partial.push((GRAPHS.to_owned(), GRAPHS_BIND.to_owned()));
    }
    let mut prefixes: Vec<String> = Vec::new();
    // The geometry's ways as the shapes give them, not narrowed to the instances that the
    // data before the write left without a geometry on the ways before (the same answers).
    let geometry = collection.geometry.widened();
    // Its pattern holds every way the boxes are read through (the first of them that gives
    // a geometry), so the quads they read hang off its tree.
    let boxes_partial = before.boxes.is_some() && {
        let pattern = geometry.pattern("?f", "?w");
        untouched(&pattern)
            || match crate::facet_reach::reaches(&pattern, "?f") {
                Some(reaches) => {
                    follow(reaches);
                    true
                }
                None => geometry.prefixes().is_some_and(|p| {
                    prefixes.extend(p);
                    true
                }),
            }
    };
    prefixes.sort_unstable();
    prefixes.dedup();
    let names = |terms: &[String]| -> String {
        terms
            .iter()
            .map(|t| format!("<{t}>"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let ask = |query: &str, out: &mut HashSet<String>| -> Result<bool, HttpError> {
        let Some(t) = timeout() else {
            return Ok(false);
        };
        match crate::ogc::each_row(entry, query, Some(t), view, |row| {
            if let Some(Some(Term::NamedNode(f))) = row.first() {
                out.insert(f.as_str().to_owned());
            }
        }) {
            Ok(()) => Ok(true),
            Err(e) if e.1 == crate::TIMED_OUT => Ok(false),
            Err(e) => Err(e),
        }
    };
    // The changed features: the touched ones it had or that are members now, and those whose
    // paths reach a touched node. A quad of a solution that changed is that of a node on its
    // way, and the way there before the first changed one is the same in the data before and
    // after, so a path prefix from the feature reaches it now.
    let mut affected: HashSet<String> = HashSet::new();
    let mut now_members: Vec<&String> = Vec::new();
    for t in &touched {
        if before.features.contains_key(t.as_str()) {
            affected.insert(t.clone());
        } else {
            now_members.push(t);
        }
    }
    let limit = before.names.len() / 2 + NAMED_CHUNK;
    for chunk in now_members.chunks(NAMED_CHUNK) {
        let chunk: Vec<String> = chunk.iter().map(|t| (*t).clone()).collect();
        let query = format!(
            "SELECT ?f WHERE {{ VALUES ?f {{ {} }} {members} }}",
            names(&chunk)
        );
        if !ask(&query, &mut affected)? {
            return Ok(None);
        }
    }
    let mut near_ends: Vec<(String, Vec<String>)> = near_ends
        .into_iter()
        .filter(|(_, ends)| !ends.is_empty())
        .map(|(way, ends)| {
            let mut ends: Vec<String> = ends.into_iter().collect();
            ends.sort_unstable();
            (way, ends)
        })
        .collect();
    near_ends.sort_unstable();
    for (way, ends) in &near_ends {
        for chunk in ends.chunks(NAMED_CHUNK) {
            let query = format!(
                "SELECT DISTINCT ?f WHERE {{ VALUES ?t {{ {} }} ?f {way} ?t . {members} }}",
                chunk.join(" ")
            );
            if !ask(&query, &mut affected)? || affected.len() > limit {
                return Ok(None);
            }
        }
    }
    for prefix in &prefixes {
        for chunk in touched.chunks(NAMED_CHUNK) {
            let query = format!(
                "SELECT DISTINCT ?f WHERE {{ VALUES ?t {{ {} }} ?f {prefix} ?t . {members} }}",
                names(chunk)
            );
            if !ask(&query, &mut affected)? || affected.len() > limit {
                return Ok(None);
            }
        }
    }
    if affected.len() > limit {
        return Ok(None);
    }
    let mut affected: Vec<String> = affected.into_iter().collect();
    affected.sort_unstable();
    // Their values and geometries, numbered as before; new features after the others.
    // Within the budget as [`make`], with the features it had.
    let limit = budget_for(entry, view, &collection.id)?;
    let mut features = Features {
        ids: before.features.clone(),
        names: before.names.clone(),
        ..Features::within(&collection.id, limit)
    };
    features.take(before.bytes())?;
    let mut read_of: Vec<Read> = vec![(Vec::new(), Vec::new(), true); partial.len()];
    let mut new_boxes: Vec<(u32, Rect<f64>)> = Vec::new();
    let mut new_shapes: HashMap<u32, Vec<Arc<Geom>>> = HashMap::new();
    let mut new_drawn: Vec<(u32, Arc<Geom>)> = Vec::new();
    let mut new_ties: HashMap<u32, Vec<Arc<Geom>>> = HashMap::new();
    let mut new_boxless: HashSet<u32> = HashSet::new();
    let mut boxes_usable = true;
    for chunk in affected.chunks(NAMED_CHUNK) {
        let only = format!("VALUES ?f {{ {} }} ", names(chunk));
        for ((_, bind), into) in partial.iter().zip(read_of.iter_mut()) {
            let Some(t) = timeout() else {
                return Ok(None);
            };
            match read(entry, &members, &only, bind, t, view, &mut features) {
                Ok((pairs, values, numeric)) => {
                    // Numbered in this chunk's own values: renumbered into the facet's.
                    let base = into.1.len() as u32;
                    into.0.extend(pairs.into_iter().map(|(f, v)| (f, base + v)));
                    into.1.extend(values);
                    into.2 &= numeric;
                }
                Err(e) if e.1 == crate::TIMED_OUT => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        if boxes_partial && boxes_usable {
            let Some(t) = timeout() else {
                return Ok(None);
            };
            match read_boxes(entry, &members, &only, &geometry, t, view, &mut features)? {
                None => return Ok(None),
                Some((Some(boxes), shapes, drawn, ties, boxless)) => {
                    new_boxes.extend(
                        boxes
                            .iter()
                            .enumerate()
                            .filter_map(|(i, b)| b.map(|b| (i as u32, b))),
                    );
                    new_shapes.extend(shapes);
                    new_drawn.extend(
                        drawn
                            .into_iter()
                            .enumerate()
                            .filter_map(|(i, g)| g.map(|g| (i as u32, g))),
                    );
                    new_ties.extend(ties);
                    new_boxless.extend(boxless);
                }
                Some((None, ..)) => boxes_usable = false,
            }
        }
    }
    // Whether every facet was read for the changed features alone (#596).
    let only_changed = whole.is_empty();
    let mut whole_read: Vec<(String, Read)> = Vec::new();
    for facet in whole {
        let Some(t) = timeout() else {
            return Ok(None);
        };
        match read(
            entry,
            &members,
            "",
            &facet.bind("?f", "?v"),
            t,
            view,
            &mut features,
        ) {
            Ok(read) => whole_read.push((facet.key.clone(), read)),
            Err(e) if features.over => return Err(e),
            Err(e) if e.1 == crate::TIMED_OUT || facet.select.is_some() => continue,
            Err(e) => return Err(e),
        }
    }
    let whole = if boxes_partial || before.boxes.is_none() {
        Some(Boxes::default())
    } else {
        match timeout() {
            Some(t) => read_boxes(entry, &members, "", &geometry, t, view, &mut features)?,
            None => None,
        }
    };
    let Some((whole_boxes, whole_shapes, whole_drawn, whole_ties, whole_boxless)) = whole else {
        return Ok(None);
    };
    let n = features.names.len();
    let replaced: HashSet<u32> = affected
        .iter()
        .filter_map(|iri| features.ids.get(iri.as_str()).copied())
        .collect();
    let mut columns: HashMap<String, Column> = HashMap::new();
    for ((key, _), (new_pairs, new_values, _)) in partial.iter().zip(read_of) {
        let old = &before.columns[key];
        // The values kept, then the new ones, each once; those no feature has now left out.
        let mut values: Vec<Option<Term>> = Vec::new();
        let mut id_of: HashMap<Option<Term>, u32> = HashMap::new();
        let mut number = |v: &Option<Term>| -> u32 {
            if let Some(&i) = id_of.get(v) {
                return i;
            }
            let i = values.len() as u32;
            values.push(v.clone());
            id_of.insert(v.clone(), i);
            i
        };
        let mut pairs: Vec<(u32, u32)> = Vec::with_capacity(old.ids.len());
        for f in 0..old.offsets.len().saturating_sub(1) as u32 {
            if replaced.contains(&f) {
                continue;
            }
            let (from, to) = old.span(f);
            for &v in &old.ids[from..to] {
                pairs.push((f, number(&old.values[v as usize])));
            }
        }
        for (f, v) in new_pairs {
            pairs.push((f, number(&new_values[v as usize])));
        }
        let numeric = values.iter().all(|v| match v {
            Some(Term::Literal(l)) => is_numeric(l.datatype().as_str()),
            _ => true,
        });
        columns.insert(key.clone(), Column::of(pairs, values, numeric, n));
    }
    for (key, (pairs, values, numeric)) in whole_read {
        columns.insert(key, Column::of(pairs, values, numeric, n));
    }
    // What changed, where (#596): the boxes before and after of the features read again,
    // when every facet and the boxes were read for those alone.
    let changed = (only_changed
        && boxes_partial
        && boxes_usable
        && !before.boxes_cut
        && before.boxes.is_some())
    .then(|| {
        let old = before.boxes.as_deref().unwrap_or_default();
        replaced
            .iter()
            .filter_map(|&f| old.get(f as usize).copied().flatten())
            .chain(new_boxes.iter().map(|(_, b)| *b))
            .collect::<Vec<Rect<f64>>>()
    });
    let (boxes, shapes, drawn, ties, boxless) = if !boxes_partial {
        (
            whole_boxes,
            whole_shapes,
            whole_drawn,
            whole_ties,
            whole_boxless,
        )
    } else if !boxes_usable {
        Boxes::default()
    } else {
        let mut boxes = before.boxes.clone().unwrap_or_default();
        boxes.resize(n, None);
        let mut shapes = before.shapes.clone();
        let mut drawn = before.drawn.clone();
        drawn.resize(n, None);
        let mut ties = before.ties.clone();
        let mut boxless = before.boxless.clone();
        for &f in &replaced {
            boxes[f as usize] = None;
            shapes.remove(&f);
            drawn[f as usize] = None;
            ties.remove(&f);
            boxless.remove(&f);
        }
        for (f, b) in new_boxes {
            boxes[f as usize] = Some(b);
        }
        for (f, g) in new_drawn {
            drawn[f as usize] = Some(g);
        }
        shapes.extend(new_shapes);
        ties.extend(new_ties);
        boxless.extend(new_boxless);
        (Some(boxes), shapes, drawn, ties, boxless)
    };
    let Features { ids, names, .. } = features;
    Ok(Some((
        Index {
            features: ids,
            names,
            columns,
            boxes,
            shapes,
            lengths: lengths_of(&drawn),
            drawn,
            ties,
            boxless,
            grid: Default::default(),
            boxes_cut: before.boxes_cut,
            signature: signature(collection),
        },
        changed,
    )))
}

/// The predicates the pattern `pattern` (SPARQL, in a `WHERE`) reads, its `EXISTS` included;
/// None when it may read any (a variable or negated predicate, a `SERVICE`) or does not parse.
fn predicates_of(pattern: &str) -> Option<HashSet<String>> {
    use spargebra::algebra::{
        AggregateExpression, Expression, GraphPattern, PropertyPathExpression,
    };
    use spargebra::term::NamedNodePattern;
    fn path(p: &PropertyPathExpression, out: &mut HashSet<String>) -> Option<()> {
        match p {
            PropertyPathExpression::NamedNode(n) => {
                out.insert(n.as_str().to_owned());
            }
            PropertyPathExpression::Reverse(p)
            | PropertyPathExpression::ZeroOrMore(p)
            | PropertyPathExpression::OneOrMore(p)
            | PropertyPathExpression::ZeroOrOne(p) => path(p, out)?,
            PropertyPathExpression::Sequence(a, b) | PropertyPathExpression::Alternative(a, b) => {
                path(a, out)?;
                path(b, out)?;
            }
            _ => return None,
        }
        Some(())
    }
    fn expression(e: &Expression, out: &mut HashSet<String>) -> Option<()> {
        match e {
            Expression::NamedNode(_)
            | Expression::Literal(_)
            | Expression::Variable(_)
            | Expression::Bound(_) => {}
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
            | Expression::Divide(a, b) => {
                expression(a, out)?;
                expression(b, out)?;
            }
            Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => {
                expression(a, out)?
            }
            Expression::In(a, more) => {
                expression(a, out)?;
                for m in more {
                    expression(m, out)?;
                }
            }
            Expression::If(a, b, c) => {
                expression(a, out)?;
                expression(b, out)?;
                expression(c, out)?;
            }
            Expression::Coalesce(more) | Expression::FunctionCall(_, more) => {
                for m in more {
                    expression(m, out)?;
                }
            }
            Expression::Exists(p) => graph(p, out)?,
        }
        Some(())
    }
    fn graph(g: &GraphPattern, out: &mut HashSet<String>) -> Option<()> {
        match g {
            GraphPattern::Bgp { patterns } => {
                for t in patterns {
                    match &t.predicate {
                        NamedNodePattern::NamedNode(n) => {
                            out.insert(n.as_str().to_owned());
                        }
                        NamedNodePattern::Variable(_) => return None,
                    }
                }
            }
            GraphPattern::Path { path: p, .. } => path(p, out)?,
            GraphPattern::Join { left, right }
            | GraphPattern::Union { left, right }
            | GraphPattern::Minus { left, right } => {
                graph(left, out)?;
                graph(right, out)?;
            }
            GraphPattern::LeftJoin {
                left,
                right,
                expression: e,
            } => {
                graph(left, out)?;
                graph(right, out)?;
                if let Some(e) = e {
                    expression(e, out)?;
                }
            }
            GraphPattern::Filter { expr, inner } => {
                expression(expr, out)?;
                graph(inner, out)?;
            }
            GraphPattern::Extend {
                inner,
                expression: e,
                ..
            } => {
                expression(e, out)?;
                graph(inner, out)?;
            }
            GraphPattern::Graph { inner, .. }
            | GraphPattern::Project { inner, .. }
            | GraphPattern::Distinct { inner }
            | GraphPattern::Reduced { inner }
            | GraphPattern::Slice { inner, .. } => graph(inner, out)?,
            GraphPattern::Group {
                inner, aggregates, ..
            } => {
                graph(inner, out)?;
                for (_, a) in aggregates {
                    if let AggregateExpression::FunctionCall { expr, .. } = a {
                        expression(expr, out)?;
                    }
                }
            }
            GraphPattern::Values { .. } => {}
            _ => return None,
        }
        Some(())
    }
    let query = spargebra::SparqlParser::new()
        .parse_query(&format!("SELECT * WHERE {{ {pattern} }}"))
        .ok()?;
    let spargebra::Query::Select { pattern, .. } = query else {
        return None;
    };
    let mut out = HashSet::new();
    graph(&pattern, &mut out)?;
    Some(out)
}

/// The features read so far, numbered in the order they come, and the bytes the build holds
/// against its budget (#809).
#[derive(Default)]
struct Features {
    ids: HashMap<Arc<str>, u32>,
    names: Vec<Arc<str>>,
    /// Bytes the build holds so far, roughly: its features, values and geometries, with the
    /// WKT it keeps while it reads them.
    held: usize,
    /// The most the build may hold ([`budget_for`]), `None` for no limit.
    limit: Option<usize>,
    /// The collection, for the error.
    collection: String,
    /// Whether the build went past `limit`: it stops, whatever the facet.
    over: bool,
}

impl Features {
    /// A build of `collection`'s index that may hold `limit` bytes.
    fn within(collection: &str, limit: Option<usize>) -> Self {
        Self {
            limit,
            collection: collection.to_owned(),
            ..Self::default()
        }
    }

    fn position(&mut self, iri: &str) -> u32 {
        if let Some(&i) = self.ids.get(iri) {
            return i;
        }
        let i = self.names.len() as u32;
        let name: Arc<str> = iri.into();
        self.names.push(Arc::clone(&name));
        self.ids.insert(name, i);
        // Its IRI, and its entries in `ids` and `names`.
        self.held += iri.len() + 64;
        i
    }

    /// Counts `bytes` more against the budget: past it, the build stops with
    /// [`too_large`]'s error.
    fn take(&mut self, bytes: usize) -> Result<(), HttpError> {
        self.held += bytes;
        match self.limit {
            Some(limit) if self.held > limit => {
                self.over = true;
                Err(too_large(&self.collection, limit))
            }
            _ => Ok(()),
        }
    }
}

/// The error of a build past its budget (#809): its facets and tiles are then read with a
/// query each, as for a collection the warm-up had no time for.
fn too_large(collection: &str, limit: usize) -> HttpError {
    HttpError(
        503,
        format!(
            "The facet index of {collection} needs more than the {} the map's facet indexes \
             have left (a quarter of the dataset's maxMemory, of --memory-limit or, with neither, \
             of the machine's memory): its facets and tiles are read with queries",
            if limit >= 10_000_000 {
                format!("{} MB", limit / 1_000_000)
            } else {
                format!("{} KB", limit / 1_000)
            }
        ),
    )
}

/// The box of each feature's geometries, by position, or None when one is in a space other
/// than CRS84's (the window's facets are then filtered in SPARQL); the
/// geometries of the features other than those of one point; and the geometry a tile draws of
/// each, by position (empty with no boxes); then the ties and [`Index::boxless`]. A geometry several features share (a section's
/// line, for its tracks) is kept once.
type Boxes = (
    Option<Vec<Option<Rect<f64>>>>,
    HashMap<u32, Vec<Arc<Geom>>>,
    Vec<Option<Arc<Geom>>>,
    HashMap<u32, Vec<Arc<Geom>>>,
    HashSet<u32>,
);

/// A feature's geometries so far on the alternative a tile draws it from: that alternative's
/// rank, and each geometry with how detailed its WKT is and the WKT (for ties).
type Best = (
    crate::geometry_ways::Rank,
    Vec<((usize, usize), Arc<Term>, Arc<Geom>)>,
);

/// A distinct WKT literal of a build, read once however many features share it (#863): the
/// literal itself, shared with [`Best`], its detail as the tiles weigh it, and its geometry.
type Seen = ((usize, usize), Arc<Geom>);

/// [`Boxes`] of the features of `members`, or None when their query ran out of `timeout`.
fn read_boxes(
    entry: &Entry,
    members: &str,
    only: &str,
    geometry: &crate::geometry_ways::Ways,
    timeout: Duration,
    view: &View,
    features: &mut Features,
) -> Result<Option<Boxes>, HttpError> {
    // With the rank of the way and alternative of each geometry, as the tiles read them, so
    // that the one they draw is known (#598). The same geometries as without.
    let query = format!(
        "SELECT ?f ?w ?r WHERE {{ {only}{members} {} }}",
        geometry.ranked("?f", "?w", "", "?r")
    );
    let mut boxes: Vec<Option<Rect<f64>>> = Vec::new();
    let mut best: HashMap<u32, Best> = HashMap::new();
    let mut shapes: HashMap<u32, Vec<Arc<Geom>>> = HashMap::new();
    // Keyed by the literal, which `best` shares: features that borrow one geometry (a line's
    // references located through the line) hold it once, not once each (#863).
    let mut parsed: HashMap<Arc<Term>, Seen> = HashMap::new();
    let mut boxless: HashSet<u32> = HashSet::new();
    let mut usable = true;
    let read = crate::ogc::try_each_row(entry, &query, Some(timeout), view, |row| {
        let Some(Some(Term::NamedNode(f))) = row.first() else {
            return Ok(());
        };
        let i = features.position(f.as_str()) as usize;
        // No value: a line between two ends of which one cannot be read.
        let Some(Some(w)) = row.get(1) else {
            boxless.insert(i as u32);
            return Ok(());
        };
        // A row's box and its entries in `best` and `shapes`.
        let mut bytes = 64;
        let (w, detail, g) = match parsed.get_key_value(w) {
            Some((w, (detail, g))) => (Arc::clone(w), *detail, Arc::clone(g)),
            None => {
                let Some(g) = parse_wkt_literal_uncached(w) else {
                    boxless.insert(i as u32);
                    return Ok(());
                };
                let detail = match w {
                    Term::Literal(l) => crate::tiles::detail(l.value()),
                    _ => (0, 0),
                };
                // The geometry, and its WKT, kept once.
                {
                    use geo::CoordsIter;
                    bytes += 64 + 16 * g.geometry.coords_count() + term_bytes(Some(w));
                }
                let w = Arc::new(w.clone());
                parsed.insert(Arc::clone(&w), (detail, Arc::clone(&g)));
                (w, detail, g)
            }
        };
        features.take(bytes)?;
        if !g.crs.is_geographic() {
            usable = false;
            return Ok(());
        }
        let Some(r) = g.geometry.bounding_rect() else {
            boxless.insert(i as u32);
            return Ok(());
        };
        let rank = match row.get(2) {
            Some(Some(Term::Literal(r))) => r.value().parse().unwrap_or(0),
            _ => 0,
        };
        match best.get_mut(&(i as u32)) {
            Some((old_rank, all)) if *old_rank == rank => {
                if !all.iter().any(|(_, _, h)| Arc::ptr_eq(h, &g)) {
                    all.push((detail, w, Arc::clone(&g)));
                }
            }
            Some((old_rank, _)) if *old_rank < rank => {}
            _ => {
                best.insert(i as u32, (rank, vec![(detail, w, Arc::clone(&g))]));
            }
        }
        // Every geometry of a feature; that of a feature of one point is dropped below.
        let had = shapes.entry(i as u32).or_default();
        if !had.iter().any(|h| Arc::ptr_eq(h, &g)) {
            had.push(Arc::clone(&g));
        }
        if boxes.len() <= i {
            boxes.resize(i + 1, None);
        }
        boxes[i] = Some(match boxes[i] {
            Some(b) => Rect::new(
                (b.min().x.min(r.min().x), b.min().y.min(r.min().y)),
                (b.max().x.max(r.max().x), b.max().y.max(r.max().y)),
            ),
            None => r,
        });
        Ok(())
    });
    // A feature of one point is in a window exactly when its box is.
    shapes.retain(|_, g| {
        g.shrink_to_fit();
        g.len() > 1 || !matches!(g[0].geometry, geo::Geometry::Point(_))
    });
    shapes.shrink_to_fit();
    match read {
        Ok(()) if usable => {
            boxes.resize(features.names.len(), None);
            boxes.shrink_to_fit();
            boxless.retain(|&i| boxes[i as usize].is_none());
            let mut drawn: Vec<Option<Arc<Geom>>> = vec![None; features.names.len()];
            let mut ties: HashMap<u32, Vec<Arc<Geom>>> = HashMap::new();
            for (i, (_, mut all)) in best {
                // Most detailed first, then by the WKT, as the tiles choose (#316).
                all.sort_by(|(da, wa, _), (db, wb, _)| {
                    db.cmp(da)
                        .then_with(|| literal_text(wa).cmp(literal_text(wb)))
                });
                drawn[i as usize] = Some(Arc::clone(&all[0].2));
                if all.len() > 1 {
                    ties.insert(i, all.into_iter().map(|(.., g)| g).collect());
                }
            }
            ties.shrink_to_fit();
            Ok(Some((Some(boxes), shapes, drawn, ties, boxless)))
        }
        Ok(()) => Ok(Some(Boxes::default())),
        // Out of time: None, so that the index is made again with more (#643).
        Err(e) if e.1 == crate::TIMED_OUT => Ok(None),
        Err(e) => Err(e),
    }
}

/// The rectangle `g` is, when it is a geographic polygon of the four corners of its box
/// without holes (a tile's window): a geometry inside the box is then inside `g`.
fn rectangle(g: &Geom) -> Option<Rect<f64>> {
    let geo::Geometry::Polygon(p) = &g.geometry else {
        return None;
    };
    let r = p.bounding_rect()?;
    let corner = |c: &geo::Coord<f64>| {
        (c.x == r.min().x || c.x == r.max().x) && (c.y == r.min().y || c.y == r.max().y)
    };
    (g.crs.is_geographic()
        && p.interiors().is_empty()
        && p.exterior().0.len() == 5
        && p.exterior().0.iter().all(corner)
        // Not folded back on itself: it covers its box.
        && geo::Area::unsigned_area(p) == r.width() * r.height())
    .then_some(r)
}

/// The bytes of a term's text, roughly.
fn term_bytes(t: Option<&Term>) -> usize {
    match t {
        Some(Term::NamedNode(n)) => n.as_str().len(),
        Some(Term::Literal(l)) => l.value().len() + 16,
        Some(_) => 32,
        None => 0,
    }
}

/// A literal's text, for ties between geometries of the same detail.
fn literal_text(t: &Term) -> &str {
    match t {
        Term::Literal(l) => l.value(),
        _ => "",
    }
}

/// One facet's (feature, value) pairs, its values, and whether its literals are all numbers.
type Read = (Vec<(u32, u32)>, Vec<Option<Term>>, bool);

/// Reads the (feature, value) pairs of the pattern `bind`, which binds `?v` for `?f`: a
/// facet's, or [`GRAPHS_BIND`].
fn read(
    entry: &Entry,
    members: &str,
    only: &str,
    bind: &str,
    timeout: Duration,
    view: &View,
    features: &mut Features,
) -> Result<Read, HttpError> {
    let query = format!("SELECT DISTINCT ?f ?v WHERE {{ {only}{members}{bind} }}");
    let mut pairs = Vec::new();
    let mut values: Vec<Option<Term>> = Vec::new();
    let mut ids: HashMap<Option<Term>, u32> = HashMap::new();
    let mut numeric = true;
    crate::ogc::try_each_row(entry, &query, Some(timeout), view, |row| {
        let Some(Some(Term::NamedNode(f))) = row.first() else {
            return Ok(());
        };
        let f = features.position(f.as_str());
        let value = row.get(1).cloned().flatten();
        if let Some(Term::Literal(l)) = &value
            && !is_numeric(l.datatype().as_str())
        {
            numeric = false;
        }
        let next = values.len() as u32;
        let mut new = 0;
        let v = *ids.entry(value.clone()).or_insert_with(|| {
            // The value, here and in `values`.
            new = 2 * (term_bytes(value.as_ref()) + 32);
            values.push(value);
            next
        });
        pairs.push((f, v));
        features.take(new + 8)
    })?;
    Ok((pairs, values, numeric))
}

/// The collections whose index is being made or updated, by dataset, grants' fingerprint and
/// collection: whether each build is done, and a signal when it is (#628).
type Makings = HashMap<(u64, Option<u64>, String), Arc<(Mutex<bool>, std::sync::Condvar)>>;
static MAKING: LazyLock<Mutex<Makings>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The one build of a collection's index that runs (#628), by the warm-up or the request that
/// makes it: dropped when that is done, however it ends, which wakes those waiting for it.
/// Reading every feature of a collection takes minutes on RINF, and a measured request and the
/// warm-up that both found no index made it twice at once before.
pub(crate) struct Making(
    (u64, Option<u64>, String),
    Arc<(Mutex<bool>, std::sync::Condvar)>,
);

/// Makes the build of `collection`'s index the caller's, or, when another builds it, waits
/// until that one is done or `wait` passes and gives `None`: its index is then kept, unless
/// that build failed or ran out of time.
pub(crate) fn making(
    entry: &Entry,
    view: &View,
    collection: &str,
    wait: Duration,
) -> Option<Making> {
    let key = (entry.id, view.fingerprint(), collection.to_owned());
    let other = {
        let mut makings = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        match makings.get(&key) {
            Some(other) => Arc::clone(other),
            None => {
                let mine = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
                makings.insert(key.clone(), Arc::clone(&mine));
                return Some(Making(key, mine));
            }
        }
    };
    let (done, signal) = &*other;
    let guard = done.lock().unwrap_or_else(|e| e.into_inner());
    drop(
        signal
            .wait_timeout_while(guard, wait, |done| !*done)
            .unwrap_or_else(|e| e.into_inner()),
    );
    None
}

/// The build of `collection`'s index for `version` for the warm-up to run: `None` once the
/// index is made, by another build it waited for, or when `timeout` passes first. A build that
/// failed is run again by the next caller.
pub(crate) fn to_make(
    entry: &Entry,
    view: &View,
    version: DataVersion,
    collection: &str,
    timeout: impl Fn() -> Option<Duration>,
) -> Option<Making> {
    loop {
        if has(entry, view, version, collection) {
            return None;
        }
        if let Some(mine) = making(entry, view, collection, timeout()?) {
            // Made while this one looked.
            return (!has(entry, view, version, collection)).then_some(mine);
        }
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        let mut makings = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        // Only this build's: one that gave up waiting may have started the next.
        if makings
            .get(&self.0)
            .is_some_and(|m| Arc::ptr_eq(m, &self.1))
        {
            makings.remove(&self.0);
        }
        drop(makings);
        let (done, signal) = &*self.1;
        *done.lock().unwrap_or_else(|e| e.into_inner()) = true;
        signal.notify_all();
    }
}

/// The builds [`make`] ran, by dataset, for the tests.
#[cfg(test)]
pub(crate) static MADE: LazyLock<Mutex<HashMap<u64, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Datasets whose builds [`make`] slows down, for the tests: so that two of them would overlap.
#[cfg(test)]
pub(crate) static SLOW: LazyLock<Mutex<HashMap<u64, Duration>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Grants' fingerprint, data version and collection.
type Key = (Option<u64>, DataVersion, String);

/// An index made, and the stamp of its last use.
type Kept = (Arc<Index>, u64);

/// The facet indexes of one dataset, for the data version they were made on: a field of its
/// [`crate::map_state::MapState`], dropped with it (#584).
#[derive(Default)]
pub(crate) struct FacetIndexes {
    kept: Mutex<HashMap<Key, Kept>>,
    /// The most bytes the indexes and the build running may hold together (#809, #796): a
    /// quarter of the dataset's `maxMemory` or of `--memory-limit`, the lower; 0 for no
    /// limit. Set by [`set_budget`] from the requests and the warm-up, which know the limits.
    budget: std::sync::atomic::AtomicUsize,
    /// The collections (by view) whose index did not fit, with the budget it did not fit in:
    /// not tried again until the budget grows, as each try reads up to the budget first.
    too_large: Mutex<HashMap<(Option<u64>, String), usize>>,
    /// Whether a build ([`make`], [`update`]) of the dataset runs, and the signal when it is
    /// done (#771): one at a time.
    building: (Mutex<bool>, std::sync::Condvar),
    /// Builds running now, and the most that ever ran at once, for the tests.
    #[cfg(test)]
    pub(crate) builds: (
        std::sync::atomic::AtomicUsize,
        std::sync::atomic::AtomicUsize,
    ),
}

/// The one build of a dataset's facet indexes that runs (#771), given back when dropped.
struct Building<'a>(&'a FacetIndexes);

impl Drop for Building<'_> {
    fn drop(&mut self) {
        // Before the slot is given back, so that the next build never counts this one.
        #[cfg(test)]
        self.0
            .builds
            .0
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        let (busy, signal) = &self.0.building;
        *busy.lock().unwrap_or_else(|e| e.into_inner()) = false;
        signal.notify_one();
    }
}

/// Waits until no other build of `entry`'s facet indexes runs, at most until `timeout` gives
/// no more time, and makes the build the caller's (#771). Each build reads every feature of
/// its collection, so 30 tiles over 31 collections on a cold server made 31 at once and
/// took gigabytes; one after the other, they take what the largest takes. `503` when the
/// time runs out first: the build is made by a later request or the background.
fn one_build<'a>(
    entry: &'a Entry,
    collection: &str,
    timeout: &impl Fn() -> Option<Duration>,
) -> Result<Building<'a>, HttpError> {
    let indexes = &entry.map.facets;
    let (busy, signal) = &indexes.building;
    let mut guard = busy.lock().unwrap_or_else(|e| e.into_inner());
    while *guard {
        let Some(left) = timeout() else {
            return Err(HttpError(
                503,
                format!(
                    "The facet index of {collection} waits for another of the dataset's: \
                     ask again shortly"
                ),
            ));
        };
        // A short step, so that a deadline that `timeout` moves is seen.
        let step = left.min(Duration::from_millis(200));
        guard = signal
            .wait_timeout(guard, step)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    *guard = true;
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::SeqCst;
        let now = indexes.builds.0.fetch_add(1, SeqCst) + 1;
        indexes.builds.1.fetch_max(now, SeqCst);
    }
    Ok(Building(indexes))
}

impl FacetIndexes {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Kept>> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Drops the indexes of limited views only, or every one (#583). Answers the bytes they
    /// held.
    pub(crate) fn forget_views(&self, limited_only: bool) -> usize {
        let mut freed = 0;
        self.lock().retain(|k, (i, _)| {
            let goes = !limited_only || k.0.is_some();
            if goes {
                freed += k.2.capacity() + i.bytes();
            }
            !goes
        });
        freed
    }

    /// The budget [`set_budget`] set last: 0 for no limit.
    pub(crate) fn budget(&self) -> usize {
        self.budget.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Drops the indexes made for data versions before `than`, whatever the grants and
    /// collection: once the warm-up for `than` is over, a window of a collection it could not
    /// index is counted on the data (#511), and the index of a collection the shapes no longer
    /// have is not kept until the restart.
    pub(crate) fn forget_older(&self, than: DataVersion) {
        self.lock().retain(|k, _| !crate::tiles::older(k.1, than));
    }

    /// One of the indexes kept, to see when it is freed, for the tests.
    #[cfg(test)]
    pub(crate) fn any(&self) -> Option<std::sync::Weak<dyn std::any::Any + Send + Sync>> {
        self.lock().values().next().map(|(i, _)| {
            let i: Arc<dyn std::any::Any + Send + Sync> = i.clone();
            Arc::downgrade(&i)
        })
    }

    /// Bytes the indexes hold but that of `collection` for the view `fingerprint`, which a
    /// build of it replaces.
    fn bytes_besides(&self, fingerprint: Option<u64>, collection: &str) -> usize {
        self.lock()
            .iter()
            .filter(|(k, _)| k.0 != fingerprint || k.2 != collection)
            .map(|(k, (i, _))| k.2.capacity() + i.bytes())
            .sum()
    }

    /// Bytes the indexes hold.
    pub(crate) fn bytes(&self) -> usize {
        self.lock()
            .iter()
            .map(|(k, (i, _))| k.2.capacity() + i.bytes())
            .sum()
    }
}

/// The budget of the facet indexes of a dataset with the memory quota `max_memory` (#809,
/// #796): a quarter of it or of the server's `--memory-limit`, the lower. With neither, a
/// quarter of the machine's memory or of the process's cgroup limit, the lower (#863), so that
/// one collection's index never takes the server down; `None` only where neither is known.
/// The tile builds take another quarter of the quota ([`crate::tiles::Budget`]).
pub(crate) fn budget(max_memory: Option<u64>) -> Option<usize> {
    let quota = max_memory.map(|q| usize::try_from(q).unwrap_or(usize::MAX));
    let process = tripletrail::store::Store::memory_limit();
    match (quota, process) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (None, None) => machine_memory(),
        (a, b) => a.or(b),
    }
    .map(|b| (b / 4).max(1))
}

/// The memory this process may use without a limit set: the machine's, or its cgroup's
/// limit when that is lower (a container's), `None` where neither can be read.
fn machine_memory() -> Option<usize> {
    static MEMORY: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *MEMORY.get_or_init(|| {
        let physical = physical_memory();
        let cgroup = cgroup_memory_limit();
        match (physical, cgroup) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    })
}

/// The machine's memory in bytes, where it can be asked.
fn physical_memory() -> Option<usize> {
    #[cfg(unix)]
    {
        // SAFETY: plain queries of system constants.
        let (pages, size) = unsafe {
            (
                libc::sysconf(libc::_SC_PHYS_PAGES),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        if pages > 0 && size > 0 {
            return usize::try_from(pages)
                .ok()?
                .checked_mul(usize::try_from(size).ok()?);
        }
    }
    None
}

/// The memory limit of the process's cgroup (v2 `memory.max`, else v1
/// `memory.limit_in_bytes`), `None` without one.
fn cgroup_memory_limit() -> Option<usize> {
    #[cfg(target_os = "linux")]
    {
        // v2: the process's own group, from /proc/self/cgroup ("0::/path").
        let own = std::fs::read_to_string("/proc/self/cgroup")
            .ok()
            .and_then(|c| {
                c.lines()
                    .find_map(|l| l.strip_prefix("0::").map(str::to_owned))
            });
        let mut v2 = Vec::new();
        if let Some(path) = own {
            v2.push(format!(
                "/sys/fs/cgroup{}/memory.max",
                path.trim_end_matches('/')
            ));
        }
        v2.push("/sys/fs/cgroup/memory.max".to_owned());
        for file in v2
            .iter()
            .map(String::as_str)
            .chain(["/sys/fs/cgroup/memory/memory.limit_in_bytes"])
        {
            if let Ok(text) = std::fs::read_to_string(file) {
                // "max", or v1's "no limit" (a huge number), mean none.
                return text
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|&b| b < 1 << 60)
                    .and_then(|b| usize::try_from(b).ok());
            }
        }
    }
    None
}

/// Sets the budget of `entry`'s facet indexes ([`budget`]). When it shrinks below what they
/// hold, those of limited views go, then the others, as under the memory quota; when it
/// grows, the collections that did not fit are tried again.
pub(crate) fn set_budget(entry: &Entry, budget: Option<usize>) {
    use std::sync::atomic::Ordering::Relaxed;
    let indexes = &entry.map.facets;
    let new = budget.unwrap_or(0);
    if indexes.budget.swap(new, Relaxed) == new {
        return;
    }
    indexes
        .too_large
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|_, at| new != 0 && new <= *at);
    if let Some(budget) = budget {
        for limited_only in [true, false] {
            if indexes.bytes() > budget {
                indexes.forget_views(limited_only);
            }
        }
    }
}

/// What a build of `collection`'s index for `view` may hold: the budget less what the other
/// indexes hold, `None` for no limit. The error of [`too_large`] when the collection did not
/// fit this budget before.
fn budget_for(entry: &Entry, view: &View, collection: &str) -> Result<Option<usize>, HttpError> {
    let indexes = &entry.map.facets;
    let budget = indexes.budget.load(std::sync::atomic::Ordering::Relaxed);
    if budget == 0 {
        return Ok(None);
    }
    if too_large_for(entry, view, collection) {
        return Err(too_large(collection, budget));
    }
    let others = indexes.bytes_besides(view.fingerprint(), collection);
    Ok(Some(budget.saturating_sub(others)))
}

/// Whether `collection`'s index did not fit the budget for `view` as it is now: not made in
/// the background either (#809).
pub(crate) fn too_large_for(entry: &Entry, view: &View, collection: &str) -> bool {
    let indexes = &entry.map.facets;
    let budget = indexes.budget.load(std::sync::atomic::Ordering::Relaxed);
    budget != 0
        && indexes
            .too_large
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(view.fingerprint(), collection.to_owned()))
            .is_some_and(|&at| budget <= at)
}

/// Remembers that `collection`'s index did not fit the budget for `view`, and logs it once.
/// Answers `e`, the build's error.
fn did_not_fit(entry: &Entry, view: &View, collection: &Collection, e: HttpError) -> HttpError {
    let indexes = &entry.map.facets;
    let budget = indexes.budget.load(std::sync::atomic::Ordering::Relaxed);
    let first = indexes
        .too_large
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((view.fingerprint(), collection.id.clone()), budget)
        .is_none();
    if first {
        eprintln!("{}: {}", entry.name, e.1);
    }
    e
}

/// The stamp of the last use of an index.
static STAMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The limited views (a caller under row policies or graph grants) of a dataset that keep
/// their facet indexes, at most (#583): each is a whole copy of the collections' facet values
/// and boxes. The index of the view used least recently goes when another one is kept; the
/// default view's is never counted, and goes only under the dataset's memory quota.
pub(crate) const LIMITED_VIEWS: usize = 8;

/// The index of `collection` for the data version `version`, if the warm-up made it.
pub(crate) fn of(
    entry: &Entry,
    view: &View,
    version: DataVersion,
    collection: &str,
) -> Option<Arc<Index>> {
    entry
        .map
        .facets
        .lock()
        .get_mut(&(view.fingerprint(), version, collection.to_owned()))
        .map(|(index, used)| {
            *used = STAMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Arc::clone(index)
        })
}

/// The index of `collection` for the newest data version before `now` with the same shapes,
/// kept until the warm-up after a write makes the new one (#501).
pub(crate) fn before(
    entry: &Entry,
    view: &View,
    now: DataVersion,
    collection: &str,
) -> Option<(DataVersion, Arc<Index>)> {
    entry
        .map
        .facets
        .lock()
        .iter()
        .filter(|(k, _)| {
            k.0 == view.fingerprint() && k.2 == collection && k.1.1 == now.1 && k.1.0 < now.0
        })
        .max_by_key(|(k, _)| k.1.0)
        .map(|(k, (i, _))| (k.1, Arc::clone(i)))
}

/// Whether the default view still has an index of a data version [`before`] `now` that the
/// warm-up has not made for `now` yet: a tile may then be drawn from it (#2184).
pub(crate) fn behind(entry: &Entry, now: DataVersion) -> bool {
    let kept = entry.map.facets.lock();
    kept.keys().any(|k| {
        k.0.is_none()
            && k.1.1 == now.1
            && k.1.0 < now.0
            && !kept.contains_key(&(None, now, k.2.clone()))
    })
}

/// Forgets the index of `collection` for `version`, made from collections that turned out to
/// differ from those made for it.
pub(crate) fn forget(entry: &Entry, view: &View, version: DataVersion, collection: &str) {
    entry
        .map
        .facets
        .lock()
        .remove(&(view.fingerprint(), version, collection.to_owned()));
}

/// What an index is read with from a collection: its members, geometry and facets.
pub(crate) fn signature(collection: &Collection) -> String {
    let mut out = format!(
        "{}\n{}",
        collection.members("?f"),
        collection.geometry.widened().pattern("?f", "?w")
    );
    for f in collection.facets.iter().filter(|f| !f.text) {
        out.push('\n');
        out.push_str(&f.key);
        out.push_str(&f.bind("?f", "?v"));
    }
    out
}

/// Whether the index of `collection` for `version` is made already.
pub(crate) fn has(entry: &Entry, view: &View, version: DataVersion, collection: &str) -> bool {
    of(entry, view, version, collection).is_some()
}

/// Keeps `index` for `version`, in place of the collection's index of an older version: that
/// one answers a window (marked stale) until then, from the data before the write (#501).
pub(crate) fn keep(
    entry: &Entry,
    view: &View,
    version: DataVersion,
    collection: &str,
    index: Index,
) {
    // Its grid made now, by the warm-up, not by the first tile that asks (about 0.1 s for
    // RINF's 31 collections).
    index.grid();
    let mut kept = entry.map.facets.lock();
    kept.retain(|k, _| k.0 != view.fingerprint() || k.2 != collection || k.1 == version);
    let used = STAMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    kept.insert(
        (view.fingerprint(), version, collection.to_owned()),
        (Arc::new(index), used),
    );
    // At most LIMITED_VIEWS limited views keep indexes (#583), this one among them.
    if let Some(this) = view.fingerprint() {
        loop {
            let mut last_use: HashMap<u64, u64> = HashMap::new();
            for (k, (_, used)) in kept.iter() {
                if let Some(fp) = k.0 {
                    let at = last_use.entry(fp).or_default();
                    *at = (*at).max(*used);
                }
            }
            if last_use.len() <= LIMITED_VIEWS {
                break;
            }
            let Some((&oldest, _)) = last_use
                .iter()
                .filter(|(fp, _)| **fp != this)
                .min_by_key(|(_, used)| **used)
            else {
                break;
            };
            kept.retain(|k, _| k.0 != Some(oldest));
        }
    }
    drop(kept);
    // Once it is found: a request that fails from now on sees it (`remember_failure`).
    entry
        .map
        .tiles
        .forget_failures(view.fingerprint(), version, collection);
}

#[cfg(test)]
mod tests {
    use super::predicates_of;

    /// Without a quota or `--memory-limit`, the facet indexes get a quarter of the machine's
    /// memory (or of the cgroup's limit), not no limit (#863).
    #[test]
    fn without_limits_the_budget_is_a_quarter_of_the_machine() {
        if tripletrail::store::Store::memory_limit().is_some() {
            return;
        }
        let machine = super::machine_memory().expect("the machine's memory, on Linux");
        assert!(machine > 1 << 20, "{machine}");
        assert_eq!(super::budget(None), Some(machine / 4));
        // A quota still wins.
        assert_eq!(super::budget(Some(4_000_000)), Some(1_000_000));
    }

    /// Facet indexes of at most [`super::LIMITED_VIEWS`] limited views are kept per dataset
    /// (#583), the one used least recently going first; the default view's is not counted.
    #[test]
    fn limited_views_keep_at_most_the_cap_of_indexes() {
        use super::{Index, LIMITED_VIEWS, View, keep, of};
        let entry = crate::admin::Entry::new(
            "views".to_owned(),
            tripletrail::Engine::new_tripletrail(),
            None,
            crate::admin::Mode::ReadWrite,
        );
        let empty = || Index {
            features: Default::default(),
            names: Vec::new(),
            columns: Default::default(),
            boxes: None,
            shapes: Default::default(),
            drawn: Vec::new(),
            lengths: Vec::new(),
            ties: Default::default(),
            boxless: Default::default(),
            boxes_cut: false,
            grid: Default::default(),
            signature: String::new(),
        };
        let view = |i: usize| View {
            graphs: Some(tripletrail::ReadableGraphs {
                default_graph: false,
                named: vec![tripletrail::oxigraph::model::NamedNode::new_unchecked(
                    format!("http://example.com/g{i}"),
                )],
            }),
            rows: None,
            query_memory: None,
            stop: None,
            turns: false,
            steps: None,
            lang: None,
        };
        let version = (1, None);
        keep(&entry, &View::default(), version, "c", empty());
        for i in 0..LIMITED_VIEWS {
            keep(&entry, &view(i), version, "c", empty());
        }
        // View 0 used again: view 1 is now the one used least recently.
        assert!(of(&entry, &view(0), version, "c").is_some());
        keep(&entry, &view(LIMITED_VIEWS), version, "c", empty());
        keep(&entry, &view(LIMITED_VIEWS + 1), version, "c", empty());
        let kept: Vec<bool> = (0..LIMITED_VIEWS + 2)
            .map(|i| of(&entry, &view(i), version, "c").is_some())
            .collect();
        assert_eq!(
            kept.iter().filter(|k| **k).count(),
            LIMITED_VIEWS,
            "{kept:?}"
        );
        assert!(kept[0] && !kept[1] && !kept[2], "{kept:?}");
        assert!(kept[LIMITED_VIEWS] && kept[LIMITED_VIEWS + 1], "{kept:?}");
        assert!(of(&entry, &View::default(), version, "c").is_some());
        // Under the memory quota: limited views first, then the default view's.
        entry.map.facets.forget_views(true);
        assert!((0..LIMITED_VIEWS + 2).all(|i| of(&entry, &view(i), version, "c").is_none()));
        assert!(of(&entry, &View::default(), version, "c").is_some());
        entry.map.facets.forget_views(false);
        assert!(of(&entry, &View::default(), version, "c").is_none());
    }

    /// The lengths match PostGIS 3.4.2's `ST_Length(geom::geography)` (#591), short segments
    /// (the fast path of `geof:metricLength`) and long ones alike.
    #[test]
    fn line_lengths_match_postgis_geography() {
        let cases = [
            ("LINESTRING(4.0 50.0, 4.1 50.0)", 7169.574827595785),
            (
                "LINESTRING(10.75 59.91, 10.7501 59.9102, 10.76 59.92, 10.8 59.95)",
                5268.75147651523,
            ),
            ("LINESTRING(18.9 69.6, 18.95 69.65)", 5906.7836507323245),
            (
                "LINESTRING(-3.7 40.4, -3.69 40.41, -3.6 40.5, -0.4 39.5)",
                308907.70210924436,
            ),
            ("LINESTRING(25.0 35.0, 25.049 35.049)", 7039.045788725639),
            (
                "MULTILINESTRING((3.0 51.0, 3.01 51.02), (3.02 51.0, 3.03 51.0))",
                3035.0108980427603,
            ),
            ("POLYGON((4.3 50.3, 4.4 50.3, 4.4 50.4, 4.3 50.3))", 0.0),
            ("POINT(4.2 50.2)", 0.0),
        ];
        for (wkt, postgis) in cases {
            let g = tripletrail::geo::parse_wkt_literal_uncached(
                &tripletrail::oxigraph::model::Term::Literal(
                    tripletrail::oxigraph::model::Literal::new_typed_literal(
                        wkt,
                        tripletrail::oxigraph::model::NamedNode::new_unchecked(super::WKT),
                    ),
                ),
            )
            .unwrap();
            let got = tripletrail::geo::line_metres(&g.geometry);
            // Far within the 0.1 % asked: a millimetre a kilometre.
            assert!(
                (got - postgis).abs() <= postgis * 1e-6,
                "{wkt}: {got} m, PostGIS {postgis} m"
            );
        }
    }

    #[test]
    fn a_pattern_s_predicates_are_read_from_its_exists_too() {
        let got = predicates_of(
            "?f <x:a>/^<x:b> ?x . BIND(IF(EXISTS { ?x <x:c> ?y }, 1, 0) AS ?v) OPTIONAL { ?f <x:d>* ?z }",
        )
        .unwrap();
        let mut got: Vec<_> = got.into_iter().collect();
        got.sort();
        assert_eq!(got, ["x:a", "x:b", "x:c", "x:d"]);
        assert!(predicates_of("?f ?p ?v").is_none());
        assert!(predicates_of("?f !<x:a> ?v").is_none());
        assert!(predicates_of("FILTER(EXISTS { ?f ?p ?v })").is_none());
    }

    #[test]
    fn rectangles_are_the_windows_of_tiles() {
        use super::{Geom, rectangle};
        use geo::{Geometry, LineString, Polygon};
        let ring = |c: &[(f64, f64)]| LineString::from(c.to_vec());
        let geom = |p: Polygon<f64>| Geom::new(Geometry::Polygon(p), tripletrail::geo::Crs::Crs84);
        let square = ring(&[
            (4.0, 50.0),
            (5.0, 50.0),
            (5.0, 51.0),
            (4.0, 51.0),
            (4.0, 50.0),
        ]);
        let r = rectangle(&geom(Polygon::new(square.clone(), vec![]))).unwrap();
        assert_eq!(
            (r.min().x, r.min().y, r.max().x, r.max().y),
            (4.0, 50.0, 5.0, 51.0)
        );
        // Folded back on itself, a triangle, a hole: not a window.
        let folded = ring(&[
            (4.0, 50.0),
            (5.0, 50.0),
            (4.0, 50.0),
            (5.0, 51.0),
            (4.0, 50.0),
        ]);
        assert!(rectangle(&geom(Polygon::new(folded, vec![]))).is_none());
        let triangle = ring(&[(4.0, 50.0), (5.0, 50.0), (5.0, 51.0), (4.0, 50.0)]);
        assert!(rectangle(&geom(Polygon::new(triangle, vec![]))).is_none());
        let hole = ring(&[(4.2, 50.2), (4.4, 50.2), (4.4, 50.4), (4.2, 50.2)]);
        assert!(rectangle(&geom(Polygon::new(square, vec![hole]))).is_none());
    }
}
