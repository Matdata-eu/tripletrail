//! The resources near those of another class, for a search's `near` (#1677): of two sets of
//! resources, those of the one with a geometry at most so many metres from a geometry of
//! another resource of the other.
//!
//! One SPARQL query answers this too ([`sparql`], which the search shows), but it joins every
//! pair: 100,000 resources and a million others within 5 km make so many that the join took
//! 28 s and 10 GB. Here a resource is done at its first neighbour, and what is held is bounded:
//! the others' geometries are held in a grid, part by part, and the resources are read past
//! each part.

use crate::admin::Entry;
use crate::area::grown;
use crate::geometry_ways::Ways;
use crate::ogc::try_each_row;
use crate::{HttpError, View};
use geo::{BoundingRect, Rect};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tripletrail::oxigraph::model::{NamedNode, Term};

const DISTANCE: &str = "http://www.opengis.net/def/function/geosparql/distance";
const METRE: &str = "http://www.opengis.net/def/uom/OGC/1.0/metre";

/// Resources and the ways to their geometries.
pub(crate) struct Side<'a> {
    /// Patterns that find the resources as `?s`.
    pub(crate) members: String,
    pub(crate) ways: &'a Ways,
}

/// The resources of `mine` with a geometry at most `dist` metres from one of another resource,
/// one of `theirs`.
pub(crate) struct Near<'a> {
    pub(crate) mine: Side<'a>,
    pub(crate) theirs: Side<'a>,
    pub(crate) dist: f64,
    /// `mine` are few or in one area: where they are is read first, and of `theirs` only what is
    /// near that.
    pub(crate) narrow: bool,
    /// Each resource with its distance to the nearest, as [`DISTANCE_VAR`] (#1679).
    pub(crate) nearest: bool,
}

/// The variable of the metres to the nearest resource of the other class.
pub(crate) const DISTANCE_VAR: &str = "?nearD";

/// Most bytes of geometries held at once, and at most half of the request's query memory.
const PART_BYTES: usize = 128 << 20;
/// The least held at once however small the query memory, so that a search ends.
const LEAST_PART_BYTES: usize = if cfg!(test) { 4 << 10 } else { 64 << 10 };
/// Most bytes the list of resources found may take, about what [`KEPT_BYTES`] keeps, and at
/// most a quarter of the query memory: a query holds it as text, as terms and as ids.
const LIST_BYTES: usize = 64 << 20;
/// What a geometry held takes beside the text of its terms.
const HELD_BYTES: usize = std::mem::size_of::<Held>() + 48;
/// How many tests and rows go between looks at the request's end.
const STEPS_PER_CHECK: u32 = 1024;
/// How many lists are kept, the last used first, and the bytes they may take together.
const KEPT: usize = 32;
const KEPT_BYTES: usize = 64 << 20;

impl Near<'_> {
    /// The filter in plain GeoSPARQL on `?s`, to be read and to run elsewhere.
    pub(crate) fn sparql(&self) -> String {
        let pairs = format!(
            "{{ SELECT DISTINCT (?s AS ?near) WHERE {{ {} }} }} {} {} {}",
            self.theirs.members,
            self.theirs.ways.pattern("?near", "?nearW"),
            self.mine.members,
            self.mine.ways.pattern("?s", "?areaW"),
        );
        let distance = format!("<{DISTANCE}>(?areaW, ?nearW, <{METRE}>)");
        let dist = self.dist;
        if self.nearest {
            format!(
                "{{ SELECT ?s (MIN({distance}) AS {DISTANCE_VAR}) WHERE {{ {pairs} \
                 FILTER(?s != ?near && {distance} <= {dist:?}) }} GROUP BY ?s }}"
            )
        } else {
            format!(
                "{{ SELECT DISTINCT ?s WHERE {{ {pairs} \
                 FILTER(?s != ?near && {distance} <= {dist:?}) }} }}"
            )
        }
    }

    /// `VALUES` of the resources found (with their distances for `nearest`), within `timeout`.
    /// Kept for the store's version and the caller's view: the rows, the count and every facet
    /// of a search ask for the same list. Those that ask while it is made wait for it.
    pub(crate) fn values(
        &self,
        entry: &Entry,
        view: &View,
        timeout: Option<Duration>,
    ) -> Result<Arc<String>, HttpError> {
        let end = End {
            at: timeout.map(|t| Instant::now() + t),
            view,
        };
        let generation = || match entry.engine.store() {
            tripletrail::store::Dataset::TripleTrail(store) => Some(store.generation()),
            _ => None,
        };
        let Some(before) = generation() else {
            return self.find(entry, view, &end).map(Arc::new);
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (entry.id, before, view.fingerprint()).hash(&mut h);
        self.sparql().hash(&mut h);
        let key = h.finish();
        let _making = {
            let mut lists = lists();
            loop {
                if let Some(found) = lists.get(key) {
                    return Ok(found);
                }
                if lists.making.insert(key) {
                    break Making(key);
                }
                end.check()?;
                lists = MADE
                    .wait_timeout(lists, Duration::from_millis(100))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        };
        let found = Arc::new(self.find(entry, view, &end)?);
        // Not when a write came in between: a part of the list may be from after it.
        if generation() == Some(before) {
            lists().put(key, Arc::clone(&found));
        }
        Ok(found)
    }

    fn find(&self, entry: &Entry, view: &View, end: &End<'_>) -> Result<String, HttpError> {
        let memory = view
            .query_memory
            .filter(|&b| b > 0)
            .map(|b| usize::try_from(b).unwrap_or(usize::MAX));
        let part_bytes = memory.map_or(PART_BYTES, |b| (b / 2).clamp(LEAST_PART_BYTES, PART_BYTES));
        let list_bytes = memory.map_or(LIST_BYTES, |b| (b / 4).min(LIST_BYTES));
        // Reading a part of the one side while the other is read: each query on half.
        let view = &view.share(2);
        let test = tripletrail::geo::function(DISTANCE)
            .ok_or_else(|| HttpError(500, format!("no function {DISTANCE}")))?;
        let metre: Term = NamedNode::new_unchecked(METRE).into();
        // The metres between two geometries, when they are near.
        let metres = |a: &Term, b: &Term| match test(&[a.clone(), b.clone(), metre.clone()]) {
            Some(Term::Literal(l)) => l.value().parse::<f64>().ok().filter(|m| *m <= self.dist),
            _ => None,
        };
        let radii = self.radii();
        // The resources found, with the distance of the nearest so far (0 when not asked for).
        let mut found: HashMap<NamedNode, f64> = HashMap::new();
        let mut bytes = 0;
        let mut steps = 0u32;
        let mut pass = |part: &[Held]| -> Result<(), HttpError> {
            let grids: Vec<Grid<'_>> = radii.iter().map(|r| Grid::new(part, *r)).collect();
            self.mine.read(entry, view, end, None, |s, w, r| {
                let before = found.get(&s).copied();
                if before.is_some() && !self.nearest {
                    return Ok(());
                }
                // In metres it may be a narrow one across the antimeridian.
                let r = if r.width() > 180.0 {
                    Rect::new((-180.0, r.min().y), (180.0, r.max().y))
                } else {
                    r
                };
                let mut nearest = before;
                for (grid, radius) in grids.iter().zip(&radii) {
                    if nearest == Some(0.0) {
                        break;
                    }
                    grid.any(&r, |b| {
                        steps += 1;
                        if steps.is_multiple_of(STEPS_PER_CHECK) {
                            end.check()?;
                        }
                        if b.of == s {
                            return Ok(false);
                        }
                        let Some(m) = metres(&w, &b.wkt) else {
                            return Ok(false);
                        };
                        if !self.nearest {
                            nearest = Some(0.0);
                            return Ok(true);
                        }
                        nearest = Some(nearest.map_or(m, |n| n.min(m)));
                        Ok(false)
                    })?;
                    // All that is within the radius was in its grid.
                    if nearest.is_some_and(|m| m <= *radius) {
                        break;
                    }
                }
                let Some(nearest) = nearest else {
                    return Ok(());
                };
                if before.is_none() {
                    bytes += s.as_str().len() + if self.nearest { 28 } else { 3 };
                    if bytes > list_bytes {
                        // The Search page knows this message by its text (search-near.js).
                        return Err(HttpError(
                            503,
                            format!(
                                "The search finds more resources near another than its memory \
                                 holds ({}): give a smaller dist, or an area",
                                found.len()
                            ),
                        ));
                    }
                }
                found.insert(s, nearest);
                Ok(())
            })
        };
        tripletrail::geo::with_strict_crs(entry.engine.strict_crs(), || {
            let mut part: Vec<Held> = Vec::new();
            let mut held = 0;
            let window = match self.narrow {
                true => match self.around_mine(entry, view, end)? {
                    Some(window) => window,
                    None => return Ok(()),
                },
                false => None,
            };
            self.theirs
                .read(entry, view, end, window.as_deref(), |of, wkt, at| {
                    held += of.as_str().len() + term_bytes(&wkt) + HELD_BYTES;
                    part.push(Held { of, wkt, at });
                    if held > part_bytes {
                        pass(&part)?;
                        part.clear();
                        held = 0;
                    }
                    Ok(())
                })?;
            if part.is_empty() {
                return Ok(());
            }
            pass(&part)
        })?;
        let mut values = String::with_capacity(bytes + 32);
        if self.nearest {
            values.push_str(&format!("VALUES (?s {DISTANCE_VAR}) {{"));
            for (s, metres) in found {
                values.push_str(&format!(" ({s} {metres:e})"));
            }
        } else {
            values.push_str("VALUES ?s {");
            for s in found.into_keys() {
                values.push(' ');
                values.push_str(&s.to_string());
            }
        }
        values.push_str(" }");
        Ok(values)
    }
}

impl Near<'_> {
    /// How far to look, in turns: at once, or for the nearest from close by outwards, so that a
    /// resource with many near it is compared with the closest few only.
    fn radii(&self) -> Vec<f64> {
        let mut radii = vec![self.dist];
        // The narrowest cells are about 100 m wide.
        while self.nearest && radii[radii.len() - 1] > 100.0 {
            radii.push(radii[radii.len() - 1] / 4.0);
        }
        radii.reverse();
        radii
    }

    /// The box (CRS84 WKT) that everything near one of `mine` meets: `None` when they have no
    /// geometry, `Some(None)` when it is not one box, across the antimeridian. Their whole
    /// geometries count, which may reach far out of a search's area.
    fn around_mine(
        &self,
        entry: &Entry,
        view: &View,
        end: &End<'_>,
    ) -> Result<Option<Option<String>>, HttpError> {
        let mut around: Option<Rect<f64>> = None;
        self.mine.read(entry, view, end, None, |_, _, r| {
            around = Some(match around {
                None => r,
                Some(a) => Rect::new(
                    geo::coord! { x: a.min().x.min(r.min().x), y: a.min().y.min(r.min().y) },
                    geo::coord! { x: a.max().x.max(r.max().x), y: a.max().y.max(r.max().y) },
                ),
            });
            Ok(())
        })?;
        Ok(around.map(|a| match grown(a, self.dist) {
            // Up to an edge of the map, what lies past it is on the other side.
            [Some(r), None] if r.min().x > -180.0 && r.max().x < 180.0 => {
                let ((x1, y1), (x2, y2)) = (r.min().x_y(), r.max().x_y());
                Some(format!(
                    "POLYGON(({x1} {y1}, {x2} {y1}, {x2} {y2}, {x1} {y2}, {x1} {y1}))"
                ))
            }
            _ => None,
        }))
    }
}

impl Side<'_> {
    /// Gives `each` every resource with an IRI and geometry, with the geometry's box in
    /// longitude and latitude; with `window`, only the geometries that meet it. A resource
    /// takes the geometries of the first way that gives it any, as [`Ways::pattern`] does.
    fn read(
        &self,
        entry: &Entry,
        view: &View,
        end: &End<'_>,
        window: Option<&str>,
        mut each: impl FnMut(NamedNode, Term, Rect<f64>) -> Result<(), HttpError>,
    ) -> Result<(), HttpError> {
        let ways = match window {
            Some(w) => vec![self.ways.filtered(
                "?s",
                "?sW",
                &format!(
                    "FILTER(<http://www.opengis.net/def/function/geosparql/sfIntersects>(?sW, \
                     \"{w}\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>))"
                ),
            )],
            None => self.ways.each("?s", "?sW"),
        };
        let mut earlier: HashSet<u128> = HashSet::new();
        let mut rows = 0u32;
        for (i, way) in ways.iter().enumerate() {
            let mut this_way = Vec::new();
            let query = format!("SELECT ?s ?sW WHERE {{ {} {way} }}", self.members);
            try_each_row(entry, &query, end.left()?, view, |row| {
                rows += 1;
                if rows.is_multiple_of(STEPS_PER_CHECK) {
                    end.check()?;
                }
                let [Some(Term::NamedNode(s)), Some(w)] = row else {
                    return Ok(());
                };
                if ways.len() > 1 {
                    let name = name_of(s);
                    if earlier.contains(&name) {
                        return Ok(());
                    }
                    if i + 1 < ways.len() {
                        this_way.push(name);
                    }
                }
                // A geometry with no box (empty, or not read) is near nothing.
                match crate::lon_lat::lon_lat_of(w).and_then(|g| g.bounding_rect()) {
                    Some(r) => each(s.clone(), w.clone(), r),
                    None => Ok(()),
                }
            })?;
            earlier.extend(this_way);
        }
        Ok(())
    }
}

/// An IRI in 128 bits, for a set of a million of them.
fn name_of(s: &NamedNode) -> u128 {
    let half = |salt: u8| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (salt, s.as_str()).hash(&mut h);
        u128::from(h.finish())
    };
    (half(0) << 64) | half(1)
}

fn term_bytes(term: &Term) -> usize {
    match term {
        Term::Literal(l) => l.value().len() + l.datatype().as_str().len(),
        _ => 0,
    }
}

/// When the work stops: the request's timeout, or its end.
struct End<'a> {
    at: Option<Instant>,
    view: &'a View,
}

impl End<'_> {
    /// The time left, or `503` as a query past it answers.
    fn left(&self) -> Result<Option<Duration>, HttpError> {
        match self.at.map(|at| at.checked_duration_since(Instant::now())) {
            None => Ok(None),
            Some(Some(left)) if !left.is_zero() => Ok(Some(left)),
            Some(_) => Err(HttpError(503, crate::TIMED_OUT.to_owned())),
        }
    }

    fn check(&self) -> Result<(), HttpError> {
        self.view.check()?;
        self.left().map(|_| ())
    }
}

/// A geometry of the other class.
struct Held {
    of: NamedNode,
    wkt: Term,
    at: Rect<f64>,
}

/// Geometries in grids of cells, by the boxes they have once grown by the distance: those near a
/// geometry are in the cells its own box meets. Each is in the grid whose cells are just wider
/// than its box, so in four cells at most, and where many are near, the first few looked at
/// hold one.
struct Grid<'a> {
    held: &'a [Held],
    dist: f64,
    /// The width of the cells, and what is in each.
    levels: Vec<(f64, Cells)>,
}

/// The geometries, by their place among those held, in each cell that has any.
type Cells = HashMap<(i32, i32), Vec<u32>>;

impl<'a> Grid<'a> {
    /// The narrowest cells, in degrees: about 100 m. Those of the next grid are 4 times wider.
    const CELL: f64 = 0.001;

    fn new(held: &'a [Held], dist: f64) -> Self {
        let mut levels: Vec<(f64, Cells)> = Vec::new();
        for (i, h) in held.iter().enumerate() {
            for r in grown(h.at, dist).iter().flatten() {
                let size = r.width().max(r.height());
                let mut level = 0;
                let mut cell = Self::CELL;
                while cell < size {
                    level += 1;
                    cell *= 4.0;
                }
                while levels.len() <= level {
                    let cell = levels.last().map_or(Self::CELL, |(cell, _)| cell * 4.0);
                    levels.push((cell, HashMap::new()));
                }
                let ((x1, y1), (x2, y2)) = span(r, cell);
                for x in x1..=x2 {
                    for y in y1..=y2 {
                        let of = levels[level].1.entry((x, y)).or_default();
                        of.push(u32::try_from(i).unwrap_or(u32::MAX));
                    }
                }
            }
        }
        levels.retain(|(_, cells)| !cells.is_empty());
        Self { held, dist, levels }
    }

    /// Whether `test` holds for a geometry whose grown box meets `r`: at the first it does.
    fn any(
        &self,
        r: &Rect<f64>,
        mut test: impl FnMut(&Held) -> Result<bool, HttpError>,
    ) -> Result<bool, HttpError> {
        // A geometry in several of the cells is tested once.
        let mut seen: HashSet<u32> = HashSet::new();
        let mut look = |among: &[u32], several: bool| -> Result<bool, HttpError> {
            for &i in among {
                let h = &self.held[i as usize];
                if grown(h.at, self.dist).iter().flatten().any(|b| meet(b, r))
                    && (!several || seen.insert(i))
                    && test(h)?
                {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        for (cell, cells) in &self.levels {
            let ((x1, y1), (x2, y2)) = span(r, *cell);
            let size = (i64::from(x2) - i64::from(x1) + 1) * (i64::from(y2) - i64::from(y1) + 1);
            if size > cells.len() as i64 {
                // A box over more cells than there are.
                for ((x, y), among) in cells {
                    if (x1..=x2).contains(x) && (y1..=y2).contains(y) && look(among, true)? {
                        return Ok(true);
                    }
                }
                continue;
            }
            for x in x1..=x2 {
                for y in y1..=y2 {
                    if let Some(among) = cells.get(&(x, y))
                        && look(among, size > 1)?
                    {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }
}

/// The first and last cells of `cell` degrees that `r` meets.
fn span(r: &Rect<f64>, cell: f64) -> ((i32, i32), (i32, i32)) {
    let at = |v: f64, o: f64| ((v - o) / cell).floor() as i32;
    (
        (at(r.min().x, -180.0), at(r.min().y, -90.0)),
        (at(r.max().x, -180.0), at(r.max().y, -90.0)),
    )
}

fn meet(a: &Rect<f64>, b: &Rect<f64>) -> bool {
    a.min().x <= b.max().x
        && b.min().x <= a.max().x
        && a.min().y <= b.max().y
        && b.min().y <= a.max().y
}

/// The lists kept, the last used first, and those being made.
#[derive(Default)]
struct Lists {
    kept: VecDeque<(u64, Arc<String>)>,
    making: HashSet<u64>,
}

static LISTS: LazyLock<Mutex<Lists>> = LazyLock::new(Mutex::default);
/// A list was made, or its making failed.
static MADE: Condvar = Condvar::new();

fn lists() -> MutexGuard<'static, Lists> {
    LISTS.lock().unwrap_or_else(|e| e.into_inner())
}

impl Lists {
    fn get(&mut self, key: u64) -> Option<Arc<String>> {
        let at = self.kept.iter().position(|(k, _)| *k == key)?;
        let found = self.kept.remove(at)?;
        let list = Arc::clone(&found.1);
        self.kept.push_front(found);
        Some(list)
    }

    fn put(&mut self, key: u64, list: Arc<String>) {
        self.kept.push_front((key, list));
        while self.kept.len() > KEPT
            || (self.kept.len() > 1
                && self.kept.iter().map(|(_, v)| v.len()).sum::<usize>() > KEPT_BYTES)
        {
            self.kept.pop_back();
        }
    }
}

/// The making of a list, over when dropped (also on an error or a panic).
struct Making(u64);

impl Drop for Making {
    fn drop(&mut self) {
        lists().making.remove(&self.0);
        MADE.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;
    use tripletrail::Engine;
    use tripletrail::oxigraph::io::RdfFormat;

    fn entry(data: &str) -> Entry {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
        Entry::new(
            "near".to_owned(),
            engine,
            None,
            crate::admin::Mode::ReadWrite,
        )
    }

    /// Two classes on both sides of the antimeridian, where a third of the resources have their
    /// geometry on a second way, and some of those one on the first way too, which then counts.
    fn data(count: usize) -> String {
        let mut seed = 11u64;
        let mut random = move |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        let mut ttl = String::from(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
        );
        for class in ["A", "B"] {
            for i in 0..count {
                let mut wkt = || {
                    let x = 179.9 + random(2_000) as f64 / 10_000.0;
                    let y = 10.0 + random(2_000) as f64 / 10_000.0;
                    // Half of the lines are far longer than the distances asked.
                    let long = [0.001, 0.05][random(2) as usize];
                    let turn = |x: f64| if x > 180.0 { x - 360.0 } else { x };
                    match random(3) {
                        0 if x + long < 180.0 || x > 180.0 => format!(
                            "LINESTRING({:.5} {y:.5}, {:.5} {:.5})",
                            turn(x),
                            turn(x + long),
                            y + long
                        ),
                        _ => format!("POINT({:.5} {y:.5})", turn(x)),
                    }
                };
                let _ = write!(ttl, "ex:{class}{i} a ex:{class} ");
                if i % 3 != 0 || i % 6 == 0 {
                    let _ = write!(ttl, "; geo:asWKT \"{}\"^^geo:wktLiteral ", wkt());
                }
                if i % 3 == 0 {
                    let _ = write!(ttl, "; ex:second \"{}\"^^geo:wktLiteral ", wkt());
                }
                ttl.push_str(".\n");
            }
        }
        ttl
    }

    fn side<'a>(class: &str, ways: &'a Ways) -> Side<'a> {
        Side {
            members: format!("?s a <http://example.com/{class}> ."),
            ways,
        }
    }

    fn names(values: &str) -> Vec<String> {
        let list = values
            .strip_prefix("VALUES ?s {")
            .and_then(|v| v.strip_suffix('}'))
            .unwrap();
        let mut names: Vec<String> = list.split_whitespace().map(str::to_owned).collect();
        names.sort();
        names
    }

    /// The resources that testing every pair finds.
    fn by_pairs(entry: &Entry, near: &Near<'_>) -> Vec<String> {
        let query = format!(
            "#pragma tt.spatial-rewrite off\nSELECT ?s WHERE {}",
            near.sparql()
        );
        let mut names: Vec<String> = crate::ogc::run(entry, &query, None, &View::default())
            .unwrap()
            .into_iter()
            .map(|r| r[0].as_ref().unwrap().to_string())
            .collect();
        names.sort();
        names
    }

    /// The list is what testing every pair gives, however few geometries are held at once.
    #[test]
    fn the_list_is_that_of_every_pair_in_any_number_of_parts() {
        let entry = entry(&data(240));
        let ways = Ways::of_paths(&[
            "<http://www.opengis.net/ont/geosparql#asWKT>",
            "<http://example.com/second>",
        ]);
        let mut sizes = Vec::new();
        for dist in [0.0, 100.0, 900.0, 5_000.0] {
            for theirs in ["A", "B"] {
                let near = Near {
                    mine: side("A", &ways),
                    theirs: side(theirs, &ways),
                    dist,
                    narrow: false,
                    nearest: false,
                };
                let expected = by_pairs(&entry, &near);
                sizes.push(expected.len());
                for (narrow, query_memory) in [(false, None), (true, None), (false, Some(40 << 10))]
                {
                    let near = Near {
                        mine: side("A", &ways),
                        theirs: side(theirs, &ways),
                        dist,
                        narrow,
                        nearest: false,
                    };
                    let view = View {
                        query_memory,
                        ..View::default()
                    };
                    let end = End {
                        at: None,
                        view: &view,
                    };
                    let found = near.find(&entry, &view, &end).unwrap();
                    assert_eq!(names(&found), expected, "{dist} m of {theirs}, {narrow}");
                }
            }
        }
        assert!(sizes.iter().any(|n| (1..100).contains(n)), "{sizes:?}");
        assert!(sizes.iter().any(|n| *n > 150), "{sizes:?}");
    }

    /// With `nearest`, each resource has the least distance of all its pairs.
    #[test]
    fn the_nearest_is_that_of_every_pair() {
        let entry = entry(&data(240));
        let ways = Ways::of_paths(&["<http://www.opengis.net/ont/geosparql#asWKT>"]);
        for dist in [0.0, 900.0, 5_000.0] {
            for theirs in ["A", "B"] {
                let near = Near {
                    mine: side("A", &ways),
                    theirs: side(theirs, &ways),
                    dist,
                    narrow: false,
                    nearest: true,
                };
                let read = |query: &str, query_memory| -> Vec<(String, f64)> {
                    let view = View {
                        query_memory,
                        ..View::default()
                    };
                    let mut rows: Vec<_> = crate::ogc::run(&entry, query, None, &view)
                        .unwrap()
                        .into_iter()
                        .map(|r| {
                            let Some(Term::Literal(m)) = &r[1] else {
                                panic!("no distance: {r:?}")
                            };
                            let name = r[0].as_ref().unwrap().to_string();
                            (name, m.value().parse().unwrap())
                        })
                        .collect();
                    rows.sort_by(|a, b| a.0.cmp(&b.0));
                    rows
                };
                let select = format!("SELECT ?s {DISTANCE_VAR} WHERE");
                let expected = read(
                    &format!(
                        "#pragma tt.spatial-rewrite off\n{select} {{ {} }}",
                        near.sparql()
                    ),
                    None,
                );
                for query_memory in [None, Some(100 << 10)] {
                    let view = View {
                        query_memory,
                        ..View::default()
                    };
                    let end = End {
                        at: None,
                        view: &view,
                    };
                    let list = near.find(&entry, &view, &end).unwrap();
                    let found = read(&format!("{select} {{ {list} }}"), None);
                    assert_eq!(found, expected, "{dist} m of {theirs}");
                }
            }
        }
    }

    /// A geometry is in the grid on both sides of the antimeridian.
    #[test]
    fn neighbours_across_the_antimeridian_are_found() {
        let entry = entry(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             ex:west a ex:A ; geo:asWKT \"POINT(179.999 10)\"^^geo:wktLiteral .\n\
             ex:east a ex:B ; geo:asWKT \"POINT(-179.999 10)\"^^geo:wktLiteral .\n",
        );
        let ways = Ways::of_paths(&["<http://www.opengis.net/ont/geosparql#asWKT>"]);
        for (mine, theirs, name) in [("A", "B", "west"), ("B", "A", "east")] {
            for narrow in [false, true] {
                let near = |dist| Near {
                    mine: side(mine, &ways),
                    theirs: side(theirs, &ways),
                    dist,
                    narrow,
                    nearest: false,
                };
                let view = View::default();
                let found = near(300.0).values(&entry, &view, None).unwrap();
                assert_eq!(names(&found), [format!("<http://example.com/{name}>")]);
                // 219 m apart.
                let found = near(200.0).values(&entry, &view, None).unwrap();
                assert!(names(&found).is_empty());
            }
        }
    }

    /// A list is kept until the data changes; a request that is stopped, out of time or out of
    /// memory ends with a 503 and leaves none.
    #[test]
    fn a_list_is_kept_and_a_stopped_request_leaves_none() {
        let entry = entry(&data(240));
        let ways = Ways::of_paths(&["<http://www.opengis.net/ont/geosparql#asWKT>"]);
        let near = Near {
            mine: side("A", &ways),
            theirs: side("B", &ways),
            dist: 5_000.0,
            narrow: false,
            nearest: false,
        };
        let (stop, _deadline) = crate::stop::Stop::new(None);
        stop.token().cancel();
        let stopped = View {
            stop: Some(stop),
            ..View::default()
        };
        assert_eq!(near.values(&entry, &stopped, None).unwrap_err().0, 503);
        let view = View::default();
        let late = near.values(&entry, &view, Some(Duration::ZERO));
        assert_eq!(late.unwrap_err().0, 503);
        // 200 names of about 25 bytes do not fit in a quarter of this.
        let small = View {
            query_memory: Some(4 << 10),
            ..View::default()
        };
        let end = End {
            at: None,
            view: &small,
        };
        let e = near.find(&entry, &small, &end).unwrap_err();
        assert_eq!(e.0, 503, "{}", e.1);
        // Then made, by several at once, and kept.
        let lists: Vec<Arc<String>> = std::thread::scope(|scope| {
            let asked: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| near.values(&entry, &View::default(), None).unwrap()))
                .collect();
            asked.into_iter().map(|a| a.join().unwrap()).collect()
        });
        assert!(lists.iter().all(|l| Arc::ptr_eq(l, &lists[0])));
        entry
            .engine
            .update("DELETE WHERE { ?s a <http://example.com/B> }")
            .unwrap();
        let after = near.values(&entry, &view, None).unwrap();
        assert!(names(&after).is_empty());
    }
}
