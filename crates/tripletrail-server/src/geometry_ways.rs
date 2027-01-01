//! The geometry of a node shape's instances as the readers read it (OGC API Features, the map's
//! tiles, the REST API and search): the `tts:geometry` ways with an `sh:path` in their order,
//! each for the instances with no value on the ways before it (#259), then, for the instances
//! with no value on any of them, the first way with `tts:lineBetween` (#148).
//!
//! `tts:lineBetween ( A B )` draws a straight line from the geometry at the end of path `A`
//! to the one at the end of `B`, such as a section of line between its two operational
//! points. In SPARQL it is `st:ST_MakeLine` of the two.
//!
//! A line way has no spatial index, so a read with a window (a map tile, `bbox`, a search
//! area) first narrows it: [`Ways::near`] keeps the instances whose line's box (the box of its
//! two ends) meets the window. The boxes are read once per store generation, caller's view
//! and way, and kept.

use crate::View;
use crate::admin::Entry;
use crate::ogc::{rdf_list, sparql_path, subject};
use geo::{BoundingRect, Rect};
use oxigraph::model::{Graph, Literal, NamedNode, NamedOrBlankNodeRef, Term, TermRef};
use oxigraph::sparql::QueryResults;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tripletrail::geo::parse_wkt_literal_uncached;

const TTS: &str = tripletrail::shapes::TTS;
const SH: &str = "http://www.w3.org/ns/shacl#";
const MAKE_LINE: &str = "http://w3id.org/tripletrail/st#ST_MakeLine";
const WKT: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";
/// The most instances a later path way is narrowed to ([`Ways::narrowed`]).
const MAX_LEFT: usize = 1000;
/// The most instances without a geometry on the first way that are looked up by name on the
/// later ones ([`Ways::narrowed`]), [`MAX_LEFT`] in a query; past it a later way is read for the
/// whole class.
const MAX_ASKED: usize = 100_000;
/// The most instances a window keeps by their lines' boxes; past it the way is read whole.
const MAX_NEAR: usize = 10_000;
/// The longest the boxes of a way's lines may take to read.
const BOXES_TIMEOUT: Duration = Duration::from_secs(60);

/// One way to a geometry.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Way {
    /// A SPARQL property path to the geometry literal.
    Path(String),
    /// A later path way for the few instances the ways before it leave without a geometry
    /// (SPARQL terms), as [`Ways::narrowed`] found them.
    Few(String, Vec<String>),
    /// The line between the geometries at the end of two property paths, for the instances
    /// `only` names (a `VALUES` clause) when a window narrowed it.
    Line(String, String, Option<String>),
}

/// The ways a node shape gives its instances' geometry, in the order the readers try them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ways(Vec<Way>);

impl Ways {
    /// The same ways with the instances a narrowed way names cut to those of `names` (SPARQL
    /// terms), for a query that reads those alone (#557): RINF's tunnels name 700 on every
    /// tile. Each way keeps its place, so the ranks are the same.
    pub(crate) fn among(&self, names: &HashSet<&str>) -> Self {
        Ways(
            self.0
                .iter()
                .map(|w| match w {
                    Way::Few(p, only) => Way::Few(
                        p.clone(),
                        only.iter()
                            .filter(|t| names.contains(t.as_str()))
                            .cloned()
                            .collect(),
                    ),
                    w => w.clone(),
                })
                .collect(),
        )
    }

    /// These ways with none narrowed to the instances the data left without a geometry on
    /// the ways before it ([`Ways::narrowed`]): the same answers, on any data.
    pub(crate) fn widened(&self) -> Self {
        Ways(
            self.0
                .iter()
                .map(|w| match w {
                    Way::Few(p, _) => Way::Path(p.clone()),
                    w => w.clone(),
                })
                .collect(),
        )
    }

    /// [`path_prefixes`] of every way's paths, or None when one cannot be followed.
    pub(crate) fn prefixes(&self) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for way in &self.0 {
            match way {
                Way::Path(p) | Way::Few(p, _) => out.extend(path_prefixes(p)?),
                Way::Line(a, b, _) => {
                    out.extend(path_prefixes(a)?);
                    out.extend(path_prefixes(b)?);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        Some(out)
    }

    /// The ways of these paths (SPARQL), in order.
    #[cfg(test)]
    pub(crate) fn of_paths(paths: &[&str]) -> Self {
        Self(paths.iter().map(|p| Way::Path((*p).to_owned())).collect())
    }

    /// The ways of `node`: `None` when it has none the readers can read.
    pub(crate) fn of(shapes: &Graph, node: NamedOrBlankNodeRef<'_>) -> Option<Self> {
        let iri = |ns: &str, local: &str| NamedNode::new_unchecked(format!("{ns}{local}"));
        let order = |s: NamedOrBlankNodeRef<'_>| -> i64 {
            match shapes.object_for_subject_predicate(s, &iri(SH, "order")) {
                Some(TermRef::Literal(l)) => l.value().trim().parse().unwrap_or(i64::MAX),
                _ => i64::MAX,
            }
        };
        let mut nodes: Vec<_> = shapes
            .objects_for_subject_predicate(node, &iri(TTS, "geometry"))
            .filter_map(subject)
            .collect();
        nodes.sort_by_key(|w| order(*w));
        // Every way with a path, in order: each for the instances without a value on the
        // ways before it (#259, a feature whose geometry comes from linked ones, round after
        // round).
        let paths = nodes.iter().filter_map(|w| {
            let p = shapes.object_for_subject_predicate(*w, &iri(SH, "path"))?;
            sparql_path(shapes, p).map(Way::Path)
        });
        let line = nodes.iter().find_map(|w| {
            let list = shapes.object_for_subject_predicate(*w, &iri(TTS, "lineBetween"))?;
            match rdf_list(shapes, list)?.as_slice() {
                [a, b] => Some(Way::Line(
                    sparql_path(shapes, *a)?,
                    sparql_path(shapes, *b)?,
                    None,
                )),
                _ => None,
            }
        });
        let ways: Vec<Way> = paths.chain(line).collect();
        (!ways.is_empty()).then_some(Ways(ways))
    }

    /// The path of the first way, when it is a path: the property the map draws.
    pub(crate) fn path(&self) -> Option<&str> {
        match self.0.first() {
            Some(Way::Path(p)) => Some(p),
            _ => None,
        }
    }

    /// Whether a path way follows the first ([`Ways::narrowed`] has work).
    pub(crate) fn has_later_paths(&self) -> bool {
        self.0.iter().skip(1).any(|w| matches!(w, Way::Path(_)))
    }

    /// These ways with each path way after the first narrowed to the instances of `class`
    /// that the ways before it leave without a geometry (#259), found once per collection
    /// (the collections are made again after a write): a way none of them has a value on
    /// goes, and one for at most [`MAX_LEFT`] of them reads those alone. Without that a tile
    /// would look for every instance on every later way, to keep those with a geometry on an
    /// earlier one out (RINF's running tracks, of which a handful take their geometry two links
    /// away: 34 s for a tile of a filter on their speed). A later way of more instances, or one
    /// whose instances could not be read in `timeout`, stays as it is.
    ///
    /// The instances without a geometry on the first way are looked up first: mostly there are
    /// none, and no later way is read, or few, and each later way is read for those alone. Read
    /// for the whole class, a way over a computed relation (`geo:sfWithin`) takes a spatial
    /// search per instance, after every write: 16 s for 200,000 of them.
    pub(crate) fn narrowed(
        &self,
        entry: &Entry,
        view: &View,
        class: &str,
        timeout: Option<Duration>,
    ) -> Ways {
        if let Some(ways) = self.narrowed_to_left(entry, view, class, timeout) {
            return ways;
        }
        let mut ways: Vec<Way> = Vec::with_capacity(self.0.len());
        for (i, way) in self.0.iter().enumerate() {
            let Way::Path(p) = way else {
                ways.push(way.clone());
                continue;
            };
            if i == 0 {
                ways.push(way.clone());
                continue;
            }
            let mut query = format!("SELECT DISTINCT ?f WHERE {{ ?f a <{class}> . ?f {p} ?g .");
            for (j, earlier) in ways.iter().enumerate() {
                query.push_str(&format!(
                    " FILTER NOT EXISTS {{ {} }}",
                    earlier.bind("?f", &format!("?x{j}"), j)
                ));
            }
            // In order: the id executor reads the instances left then, where under a limit
            // alone the evaluator tests each instance (#889: 1.5 s instead of 0.1 for the
            // 406,000 net relations of the bench's `large` dataset, which none are left of).
            query.push_str(&format!(" }} ORDER BY ?f LIMIT {}", MAX_LEFT + 1));
            let Ok(rows) = crate::ogc::run(entry, &query, timeout, view) else {
                ways.push(way.clone());
                continue;
            };
            let left: Vec<String> = rows
                .iter()
                .filter_map(|r| match r.first() {
                    Some(Some(Term::NamedNode(n))) => Some(n.to_string()),
                    _ => None,
                })
                .collect();
            if left.len() > MAX_LEFT || left.len() < rows.len() {
                // Too many, or blank nodes a VALUES clause cannot name.
                ways.push(way.clone());
            } else if !left.is_empty() {
                ways.push(Way::Few(p.clone(), left));
            }
        }
        Ways(ways)
    }

    /// [`Ways::narrowed`] from the instances that the first way leaves without a geometry:
    /// `None` when they are more than [`MAX_ASKED`], cannot be named or could not be read.
    fn narrowed_to_left(
        &self,
        entry: &Entry,
        view: &View,
        class: &str,
        timeout: Option<Duration>,
    ) -> Option<Ways> {
        let (first, later) = self.0.split_first()?;
        let named = |query: &str| -> Option<Vec<String>> {
            let rows = crate::ogc::run(entry, query, timeout, view).ok()?;
            rows.iter()
                .map(|r| match r.first() {
                    Some(Some(Term::NamedNode(n))) => Some(n.to_string()),
                    _ => None,
                })
                .collect()
        };
        let mut left = named(&format!(
            "SELECT DISTINCT ?f WHERE {{ ?f a <{class}> . FILTER NOT EXISTS {{ {} }} }} \
             ORDER BY ?f LIMIT {}",
            first.bind("?f", "?x", 0),
            MAX_ASKED + 1
        ))?;
        if left.len() > MAX_ASKED {
            return None;
        }
        // Those of `left` that `p` gives a geometry, until they are more than a way may name.
        // `None` when they could not be read.
        let until = timeout.map(|t| Instant::now() + t);
        let on = |p: &str, left: &[String]| -> Option<Vec<String>> {
            let mut here = Vec::new();
            for some in left.chunks(MAX_LEFT) {
                if here.len() > MAX_LEFT {
                    break;
                }
                if until.is_some_and(|u| Instant::now() > u) {
                    return None;
                }
                here.extend(named(&format!(
                    "SELECT DISTINCT ?f WHERE {{ VALUES ?f {{ {} }} ?f {p} ?g }} ORDER BY ?f",
                    some.join(" ")
                ))?);
            }
            Some(here)
        };
        let mut ways = vec![first.clone()];
        for way in later {
            let Way::Path(p) = way else {
                ways.push(way.clone());
                continue;
            };
            if left.is_empty() {
                continue;
            }
            let Some(here) = on(p, &left).filter(|here| here.len() <= MAX_LEFT) else {
                // Could not be read, or gives a geometry to more than can be named: it stays
                // as it is, and the ways after it look at the same instances.
                ways.push(way.clone());
                continue;
            };
            if !here.is_empty() {
                let found: HashSet<&String> = here.iter().collect();
                left.retain(|f| !found.contains(f));
                ways.push(Way::Few(p.clone(), here));
            }
        }
        Some(Ways(ways))
    }

    /// These ways for a read within `window` (WKT in CRS84) by `s`, a variable: the line way
    /// keeps the instances whose line's box meets the window, or goes when none does. It is
    /// read whole when the boxes are unknown (another store, a failed read) or too many meet
    /// the window.
    pub(crate) fn near(&self, entry: &Entry, view: &View, s: &str, window: &str) -> Ways {
        let Some(area) = parse_wkt_literal_uncached(
            &Literal::new_typed_literal(window, NamedNode::new_unchecked(WKT)).into(),
        )
        .and_then(|g| crate::lon_lat::lon_lat(&g)) else {
            return self.clone();
        };
        // The window's boxes (two across the antimeridian), compared box to box: cheap for
        // many lines, and a box too many only costs the exact test in SPARQL.
        let area: Vec<Rect<f64>> = match &area {
            geo::Geometry::MultiPolygon(m) => {
                m.0.iter().filter_map(|p| p.bounding_rect()).collect()
            }
            g => g.bounding_rect().into_iter().collect(),
        };
        let meets = |r: &Rect<f64>| {
            area.iter().any(|w| {
                r.min().x <= w.max().x
                    && w.min().x <= r.max().x
                    && r.min().y <= w.max().y
                    && w.min().y <= r.max().y
            })
        };
        let mut ways = Vec::new();
        for (i, way) in self.0.iter().enumerate() {
            let Way::Line(a, b, _) = way else {
                ways.push(way.clone());
                continue;
            };
            let Lookup::Read(Some(boxes)) = boxes(entry, view, &self.0[..i], a, b) else {
                ways.push(way.clone());
                continue;
            };
            let mut near: Vec<&NamedNode> = boxes
                .iter()
                .filter(|(_, r)| meets(r))
                .map(|(f, _)| f)
                .collect();
            near.dedup();
            if near.is_empty() {
                continue;
            }
            if near.len() > MAX_NEAR || !s.starts_with('?') {
                ways.push(way.clone());
                continue;
            }
            let values: Vec<String> = near.iter().map(|f| f.to_string()).collect();
            let only = format!("VALUES {s} {{ {} }}", values.join(" "));
            ways.push(Way::Line(a.clone(), b.clone(), Some(only)));
        }
        Ways(ways)
    }

    /// Reads the boxes of the line ways' lines for the store as it is now, as [`Ways::near`]
    /// takes them, and waits for them until `until`: the map's warm-up does, so that the first
    /// window after it does not make every line of the way (#479: 0.5 s of RINF's 43,576
    /// sections of line, none of which takes its line from its ends). Whether all were read,
    /// or could not be (another store).
    pub(crate) fn read_line_boxes(&self, entry: &Entry, view: &View, until: Instant) -> bool {
        for (i, way) in self.0.iter().enumerate() {
            let Way::Line(a, b, _) = way else {
                continue;
            };
            loop {
                match boxes(entry, view, &self.0[..i], a, b) {
                    Lookup::Read(_) => break,
                    Lookup::Reading if Instant::now() < until => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Lookup::Reading => return false,
                }
            }
        }
        true
    }

    /// These ways for the instances `values` (SPARQL terms) only, bound to `s`: a line way
    /// makes the lines of those alone (a `VALUES` outside it would not reach into it).
    pub(crate) fn only(&self, s: &str, values: &[String]) -> Ways {
        let only = format!("VALUES {s} {{ {} }}", values.join(" "));
        Ways(
            self.0
                .iter()
                .map(|w| match w {
                    Way::Line(a, b, None) => Way::Line(a.clone(), b.clone(), Some(only.clone())),
                    w => w.clone(),
                })
                .collect(),
        )
    }

    /// A graph pattern that binds `o` to each geometry of `s` (a variable or an IRI, as
    /// SPARQL text).
    pub(crate) fn pattern(&self, s: &str, o: &str) -> String {
        self.filtered(s, o, "")
    }

    /// One graph pattern per way, in their order, each binding `o` to the geometries of `s`
    /// on that way alone: a reader that keeps, for each instance, those of the first way that
    /// gives it any has [`Ways::pattern`]'s answers without its `NOT EXISTS` beside each later
    /// way (#877: 2 s for RINF's tunnels, whose shapes give eleven ways).
    pub(crate) fn each(&self, s: &str, o: &str) -> Vec<String> {
        self.0
            .iter()
            .enumerate()
            .map(|(i, way)| way.bind(s, o, i))
            .collect()
    }

    /// [`Ways::pattern`] with `filter` (SPARQL on `o`, such as a `FILTER`) next to each way, so
    /// that a spatial filter stays beside the path it can use an index for.
    pub(crate) fn filtered(&self, s: &str, o: &str, filter: &str) -> String {
        self.picked(s, o, filter, Pick::All)
    }

    /// [`Ways::filtered`] with each alternative of a path (`A|B|C`) only for the instances
    /// that the alternatives before it give no geometry: the shape lists them from the one to
    /// take first, as a track's own line before that of the section it is part of, which the
    /// most detailed of them all would take (#316). The items draw these; filters and counts,
    /// which ask only whether there is a geometry, need not.
    pub(crate) fn chosen(&self, s: &str, o: &str, filter: &str) -> String {
        self.picked(s, o, filter, Pick::First)
    }

    /// [`Ways::filtered`] that binds `rank` to the [`Rank`] of the alternative each geometry
    /// comes from, for a reader that keeps the lowest and then asks [`Ways::earlier`] about
    /// those it kept of a later alternative: the tiles, whose window would leave a `NOT
    /// EXISTS` beside each alternative after the first to test every candidate in it (z6
    /// tiles of RINF 13% slower).
    pub(crate) fn ranked(&self, s: &str, o: &str, filter: &str, rank: &str) -> String {
        self.picked(s, o, filter, Pick::Ranked(rank))
    }

    /// A graph pattern that holds when `s` (SPARQL text) has a geometry on an alternative
    /// before the one of `rank`, in the same way; `None` when there is none before it.
    pub(crate) fn earlier(&self, s: &str, rank: Rank) -> Option<String> {
        let (way, alt) = (rank / RANKS_PER_WAY, rank % RANKS_PER_WAY);
        let Some(Way::Path(p)) = self.0.get(usize::try_from(way).ok()?) else {
            return None;
        };
        let before: Vec<String> = alternatives(p)
            .into_iter()
            .take(usize::try_from(alt).ok()?)
            .map(|a| format!("{{ {s} {a} ?earlier . }}"))
            .collect();
        (!before.is_empty()).then(|| before.join(" UNION "))
    }

    fn picked(&self, s: &str, o: &str, filter: &str, pick: Pick<'_>) -> String {
        let filter = if filter.is_empty() {
            String::new()
        } else {
            format!(" {filter}")
        };
        if let [Way::Path(p)] = self.0.as_slice() {
            return path_filtered(s, p, o, &filter, pick, 0);
        }
        if self.0.is_empty() {
            // A window none of the lines meets.
            return "{ FILTER(false) }".to_owned();
        }
        let mut branches = Vec::new();
        for (i, way) in self.0.iter().enumerate() {
            let alternatives = match way {
                Way::Path(p) if !filter.is_empty() || pick != Pick::All => alternatives(p),
                _ => Vec::new(),
            };
            let offset = i as Rank * RANKS_PER_WAY;
            let (mut branch, filter) = if alternatives.len() > 1 {
                let Way::Path(p) = way else { unreachable!() };
                (path_filtered(s, p, o, &filter, pick, offset), String::new())
            } else {
                (way.bind(s, o, i), format!("{filter}{}", pick.bind(offset)))
            };
            // The instances with a geometry on an earlier way take that one.
            for (j, earlier) in self.0[..i].iter().enumerate() {
                let x = format!("{o}_{i}_{j}");
                branch.push_str(&format!(
                    " FILTER NOT EXISTS {{ {} }}",
                    earlier.bind(s, &x, j)
                ));
            }
            branches.push(format!("{{ {branch}{filter} }}"));
        }
        branches.join(" UNION ")
    }
}

/// Where a geometry comes from: its way's place times [`RANKS_PER_WAY`] plus its
/// alternative's place in that way's path, so the lower the earlier the shape lists it.
pub(crate) type Rank = i64;
const RANKS_PER_WAY: Rank = 1024;

/// Which of a path's alternatives a pattern gives (see [`Ways::picked`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick<'a> {
    /// All of them.
    All,
    /// Each for the instances the ones before it give no geometry.
    First,
    /// All of them, with their [`Rank`] bound to the variable.
    Ranked(&'a str),
}

impl Pick<'_> {
    /// The `BIND` of a rank, for `Ranked`.
    fn bind(self, rank: Rank) -> String {
        match self {
            Pick::Ranked(v) => format!(" BIND({rank} AS {v})"),
            _ => String::new(),
        }
    }
}

/// `s p o` with `filter` beside it. A path of alternatives (`A|B|C`) becomes a `UNION` of
/// them, each with the filter: a spatial filter then uses the index for each, where beside the
/// alternatives as a whole it was tested on every instance's geometry (1.3 s for a map tile of
/// RINF Germany's tracks, 4 ms as a union, #947). The answers are the same, as a path of
/// alternatives is the union of its alternatives.
///
/// `pick` says which alternatives, and their ranks start at `offset` (see [`Ways::picked`]).
fn path_filtered(s: &str, p: &str, o: &str, filter: &str, pick: Pick<'_>, offset: Rank) -> String {
    let alternatives = if filter.is_empty() && pick == Pick::All {
        Vec::new()
    } else {
        alternatives(p)
    };
    if alternatives.len() < 2 {
        return format!("{s} {p} {o} .{filter}{}", pick.bind(offset));
    }
    alternatives
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let before: String = if pick == Pick::First {
                alternatives[..i]
                    .iter()
                    .enumerate()
                    .map(|(j, b)| format!(" FILTER NOT EXISTS {{ {s} {b} {o}_alt_{i}_{j} . }}"))
                    .collect()
            } else {
                String::new()
            };
            let bind = pick.bind(offset + i as Rank);
            format!("{{ {s} {a} {o} .{before}{filter}{bind} }}")
        })
        .collect::<Vec<_>>()
        .join(" UNION ")
}

/// The alternatives of a SPARQL property path at its top level (`(A|B)/C` has one), outer
/// parentheses aside; IRIs are skipped whole, as they may hold parentheses.
fn alternatives(path: &str) -> Vec<String> {
    let mut path = path.trim();
    // Outer parentheses around the whole path.
    while path.starts_with('(') && path.ends_with(')') && closes_at_end(path) {
        path = path[1..path.len() - 1].trim();
    }
    let mut out = Vec::new();
    let (mut depth, mut start, mut iri) = (0i32, 0, false);
    for (i, c) in path.char_indices() {
        match c {
            '<' if !iri => iri = true,
            '>' if iri => iri = false,
            '(' if !iri => depth += 1,
            ')' if !iri => depth -= 1,
            '|' if !iri && depth == 0 => {
                out.push(path[start..i].trim().to_owned());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(path[start..].trim().to_owned());
    out
}

/// The paths from a node to every node before the last one on `path` (SPARQL): a quad of a
/// solution of `path` from `f` is a quad of the node one of these reaches from `f`, or of `f`
/// itself (#508). `<a>/(<b>|<c>)/<d>` gives `<a>` and `<a>/(<b>|<c>)`. None for a path this
/// cannot follow: one that repeats (`*`, `+`), or inverts a group.
pub(crate) fn path_prefixes(path: &str) -> Option<Vec<String>> {
    let mut path = path.trim();
    while path.starts_with('(') && path.ends_with(')') && closes_at_end(path) {
        path = path[1..path.len() - 1].trim();
    }
    let alternatives = alternatives(path);
    if alternatives.len() > 1 {
        let mut out = Vec::new();
        for a in &alternatives {
            out.extend(path_prefixes(a)?);
        }
        out.sort_unstable();
        out.dedup();
        return Some(out);
    }
    // The steps of the sequence, split at the `/` outside IRIs and parentheses.
    let (mut steps, mut depth, mut start, mut iri) = (Vec::new(), 0i32, 0, false);
    for (i, c) in path.char_indices() {
        match c {
            '<' if !iri => iri = true,
            '>' if iri => iri = false,
            '(' if !iri => depth += 1,
            ')' if !iri => depth -= 1,
            '*' | '+' if !iri => return None,
            '/' if !iri && depth == 0 => {
                steps.push(path[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    steps.push(path[start..].trim());
    let mut out = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        let before = steps[..i].join("/");
        if !before.is_empty() {
            out.push(before.clone());
        }
        if step.starts_with("^(") {
            return None;
        }
        // A group, optional or not: the nodes inside it. A negated set (`!(…)`) is one step.
        let group = step.strip_suffix('?').unwrap_or(step);
        if group.starts_with('(') && closes_at_end(group) {
            for inner in path_prefixes(group)? {
                out.push(if before.is_empty() {
                    inner
                } else {
                    format!("{before}/{inner}")
                });
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    Some(out)
}

/// Whether the parenthesis opening `path` closes at its end.
fn closes_at_end(path: &str) -> bool {
    let (mut depth, mut iri) = (0i32, false);
    for (i, c) in path.char_indices() {
        match c {
            '<' if !iri => iri = true,
            '>' if iri => iri = false,
            '(' if !iri => depth += 1,
            ')' if !iri => {
                depth -= 1;
                if depth == 0 {
                    return i == path.len() - 1;
                }
            }
            _ => {}
        }
    }
    false
}

impl Way {
    /// The way as a pattern binding `o`; `i` keeps its own variables apart.
    fn bind(&self, s: &str, o: &str, i: usize) -> String {
        match self {
            Way::Path(p) => format!("{s} {p} {o} ."),
            Way::Few(p, only) if s.starts_with('?') => {
                format!("VALUES {s} {{ {} }} {s} {p} {o} .", only.join(" "))
            }
            Way::Few(p, only) if only.iter().any(|t| t == s) => format!("{s} {p} {o} ."),
            Way::Few(..) => "FILTER(false)".to_owned(),
            Way::Line(a, b, only) => {
                let (from, to) = (format!("{o}_{i}a"), format!("{o}_{i}b"));
                let only = only.as_deref().map(|v| format!("{v} ")).unwrap_or_default();
                format!(
                    "{only}{s} {a} {from} . {s} {b} {to} . BIND(<{MAKE_LINE}>({from}, {to}) AS {o})"
                )
            }
        }
    }
}

/// The instances of a line way, each with the box of its line (CRS84), sorted by instance.
type Boxes = Arc<Vec<(NamedNode, Rect<f64>)>>;
/// Caller's view, store generation and the way (its ends and the ways before it).
type BoxKey = (Option<u64>, u64, String);

enum Slot {
    /// Being read in the background.
    Reading,
    /// Read (`None`: they could not be, or would take too much memory), with their size in
    /// bytes and when they were last used.
    Read(Option<Boxes>, usize, u64),
}

/// The boxes of a dataset's line ways: a field of its [`crate::map_state::MapState`], dropped
/// with it (#584). A read in the background holds it until the read is over, not the dataset.
#[derive(Default)]
pub(crate) struct BoxCache {
    slots: HashMap<BoxKey, Slot>,
    /// The bytes of the boxes kept.
    bytes: usize,
    /// A clock for the least recently used.
    clock: u64,
}

impl BoxCache {
    /// Takes out the slots of `key`'s view and way at other generations than `keep` (the
    /// slots being read stay: their reader puts them back).
    fn drop_others(&mut self, key: &BoxKey, keep: u64) {
        let same = |k: &BoxKey| k.0 == key.0 && k.2 == key.2 && k.1 != keep;
        let mut freed = 0;
        self.slots.retain(|k, slot| match slot {
            Slot::Read(_, bytes, _) if same(k) => {
                freed += *bytes;
                false
            }
            _ => true,
        });
        self.bytes -= freed;
    }
}

/// The boxes of a dataset, shared with the background reads.
pub(crate) type SharedBoxes = Arc<Mutex<BoxCache>>;
/// The most bytes of boxes a dataset keeps, over all keys; one set of more than half of it is
/// not kept.
const MAX_BOX_BYTES: usize = 128 << 20;
/// The most slots a dataset keeps, read or empty.
const MAX_BOX_SLOTS: usize = 256;

/// What [`boxes`] found.
enum Lookup {
    /// The boxes, or `None` when they cannot be read (another store, a failed read, too many).
    Read(Option<Boxes>),
    /// They are being read.
    Reading,
}

/// The boxes of the lines from `a` to `b`, for the instances with no geometry on `before`, at
/// the store's generation. `Reading` while they are read (in the background, once per
/// dataset, view and way at a time, so no request waits for them, and a store written to
/// often is read again only when the last read is done).
fn boxes(entry: &Entry, view: &View, before: &[Way], a: &str, b: &str) -> Lookup {
    let tripletrail::store::Dataset::TripleTrail(store) = entry.engine.store() else {
        return Lookup::Read(None);
    };
    let generation = store.generation();
    let mut query = format!("SELECT ?f ?a ?b WHERE {{ ?f {a} ?a . ?f {b} ?b .");
    for (j, earlier) in before.iter().enumerate() {
        query.push_str(&format!(
            " FILTER NOT EXISTS {{ {} }}",
            earlier.bind("?f", &format!("?x{j}"), j)
        ));
    }
    query.push_str(" }");
    let key: BoxKey = (view.fingerprint(), generation, query.clone());
    let shared = Arc::clone(&entry.map.boxes);
    {
        let mut cache = shared.lock().unwrap_or_else(|e| e.into_inner());
        cache.clock += 1;
        let now = cache.clock;
        match cache.slots.get_mut(&key) {
            Some(Slot::Read(boxes, _, used)) => {
                *used = now;
                return Lookup::Read(boxes.clone());
            }
            Some(Slot::Reading) => return Lookup::Reading,
            None => {}
        }
        let reading = cache
            .slots
            .iter()
            .any(|(k, slot)| matches!(slot, Slot::Reading) && k.0 == key.0 && k.2 == key.2);
        if reading {
            return Lookup::Reading;
        }
        cache.slots.insert(key.clone(), Slot::Reading);
    }
    let (engine, view, failed) = (entry.engine.clone(), view.clone(), key.clone());
    let kept = Arc::clone(&shared);
    let spawned = std::thread::Builder::new()
        .name("tripletrail-line-boxes".into())
        .spawn(move || {
            let boxes = read_boxes(&engine, &view, &query);
            let bytes = boxes.as_ref().map_or(0, |b| {
                b.iter()
                    .map(|(f, _)| f.as_str().len() + std::mem::size_of::<(NamedNode, Rect<f64>)>())
                    .sum()
            });
            let boxes = boxes.filter(|_| bytes <= MAX_BOX_BYTES / 2);
            let bytes = if boxes.is_some() { bytes } else { 0 };
            let mut guard = kept.lock().unwrap_or_else(|e| e.into_inner());
            let cache = &mut *guard;
            cache.clock += 1;
            let now = cache.clock;
            cache.drop_others(&key, key.1);
            cache.slots.insert(key, Slot::Read(boxes, bytes, now));
            cache.bytes += bytes;
            // The least recently used go until the rest fits, in bytes and in slots (an empty
            // or failed read takes no bytes, but its key holds the way's query).
            while cache.bytes > MAX_BOX_BYTES || cache.slots.len() > MAX_BOX_SLOTS {
                let Some(oldest) = cache
                    .slots
                    .iter()
                    .filter_map(|(k, s)| match s {
                        Slot::Read(_, _, used) => Some((*used, k.clone())),
                        Slot::Reading => None,
                    })
                    .min()
                    .map(|(_, k)| k)
                else {
                    break;
                };
                if let Some(Slot::Read(_, b, _)) = cache.slots.remove(&oldest) {
                    cache.bytes -= b;
                }
            }
        });
    if spawned.is_err() {
        shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .slots
            .remove(&failed);
        return Lookup::Read(None);
    }
    Lookup::Reading
}

fn read_boxes(engine: &tripletrail::Engine, view: &View, query: &str) -> Option<Boxes> {
    let (engine, _deadline) = crate::with_deadline(engine, Some(BOXES_TIMEOUT));
    let Ok(QueryResults::Solutions(rows)) = engine.query_with_options(query, view.options()) else {
        return None;
    };
    let rect = |t: Option<&Term>| -> Option<Rect<f64>> {
        let [x1, y1, x2, y2] = crate::lon_lat::lon_lat_box(&engine, t?)?;
        Some(Rect::new((x1, y1), (x2, y2)))
    };
    let mut out = Vec::new();
    for row in rows {
        // A failed row (a timeout) leaves the boxes unknown rather than short.
        let row = row.ok()?;
        let Some(Term::NamedNode(f)) = row.get("f") else {
            continue;
        };
        let (Some(a), Some(b)) = (rect(row.get("a")), rect(row.get("b"))) else {
            continue;
        };
        let r = Rect::new(
            (a.min().x.min(b.min().x), a.min().y.min(b.min().y)),
            (a.max().x.max(b.max().x), a.max().y.max(b.max().y)),
        );
        out.push((f.clone(), r));
    }
    out.sort_by(|x, y| x.0.as_str().cmp(y.0.as_str()));
    Some(Arc::new(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Later ways go when the first gives every instance a geometry, and name the few it
    /// leaves without otherwise, each on the first way that gives it one.
    #[test]
    fn later_ways_keep_only_the_instances_left() {
        use oxigraph::io::RdfFormat;
        let narrowed = |data: &str| {
            let engine = tripletrail::Engine::new_tripletrail();
            let data = format!("PREFIX ex: <http://example.com/>\n{data}");
            engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
            let entry = Entry::new(
                "ways".to_owned(),
                engine,
                None,
                crate::admin::Mode::ReadWrite,
            );
            let ways = Ways::of_paths(&[
                "<http://example.com/a>",
                "<http://example.com/b>",
                "<http://example.com/c>",
            ]);
            ways.narrowed(&entry, &View::default(), "http://example.com/C", None)
        };
        let path = |p: &str| Way::Path(format!("<http://example.com/{p}>"));
        let few = |p: &str, f: &[&str]| {
            let f = f.iter().map(|f| format!("<http://example.com/{f}>"));
            Way::Few(format!("<http://example.com/{p}>"), f.collect())
        };
        let all = "ex:f a ex:C ; ex:a 1 ; ex:b 2 . ex:g a ex:C ; ex:a 1 ; ex:c 2 . ex:x ex:b 3 .";
        assert_eq!(narrowed(all).0, [path("a")]);
        let some = "ex:h a ex:C ; ex:b 1 ; ex:c 2 . ex:i a ex:C ; ex:c 2 . ex:j a ex:C .";
        assert_eq!(
            narrowed(&format!("{all} {some}")).0,
            [path("a"), few("b", &["h"]), few("c", &["i"])]
        );
        // A blank node cannot be named: its way is read for every instance, as before.
        assert_eq!(
            narrowed(&format!("{all} {some} [] a ex:C ; ex:b 1 .")).0,
            [path("a"), path("b"), few("c", &["i"])]
        );
        // More than are named: those with a value on a later way may still be few.
        let many: String = (0..=MAX_LEFT)
            .map(|i| format!("ex:m{i} a ex:C .\n"))
            .collect();
        assert_eq!(
            narrowed(&format!("{all} {some} {many}")).0,
            [path("a"), few("b", &["h"]), few("c", &["i"])]
        );
        // More than are named have a value on a later way: it is read for every instance.
        let valued: String = (0..=MAX_LEFT)
            .map(|i| format!("ex:m{i} a ex:C ; ex:b 1 .\n"))
            .collect();
        assert_eq!(
            narrowed(&format!("{all} {some} {valued}")).0,
            [path("a"), path("b"), few("c", &["h", "i"])]
        );
    }

    /// The boxes of a line way are their dataset's (#584): another dataset has none, and they
    /// go with the dataset's entry, even while it is the one that read them.
    #[test]
    fn line_boxes_are_their_datasets() {
        use oxigraph::io::RdfFormat;
        let entry = |data: &str| {
            let engine = tripletrail::Engine::new_tripletrail();
            engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
            Arc::new(Entry::new(
                "lines".to_owned(),
                engine,
                None,
                crate::admin::Mode::ReadWrite,
            ))
        };
        let lines = entry(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             ex:s ex:from [ geo:asWKT \"POINT(4.4 50.8)\"^^geo:wktLiteral ] ;\n\
                  ex:to [ geo:asWKT \"POINT(4.5 50.9)\"^^geo:wktLiteral ] .\n",
        );
        let other = entry("");
        let ways = Ways(vec![Way::Line(
            "<http://example.com/from>/<http://www.opengis.net/ont/geosparql#asWKT>".into(),
            "<http://example.com/to>/<http://www.opengis.net/ont/geosparql#asWKT>".into(),
            None,
        )]);
        let until = Instant::now() + Duration::from_secs(10);
        assert!(ways.read_line_boxes(&lines, &View::default(), until));
        let read = |e: &Entry| {
            e.map
                .boxes
                .lock()
                .unwrap()
                .slots
                .values()
                .filter_map(|s| match s {
                    Slot::Read(Some(b), _, _) => Some(Arc::downgrade(b)),
                    _ => None,
                })
                .next()
        };
        let kept = read(&lines).expect("the boxes are kept");
        assert_eq!(kept.upgrade().unwrap().len(), 1);
        assert!(other.map.boxes.lock().unwrap().slots.is_empty());
        drop(lines);
        // Once the background read that kept them has let go of the cache too.
        let deadline = Instant::now() + Duration::from_secs(10);
        while kept.upgrade().is_some() {
            assert!(
                Instant::now() < deadline,
                "the boxes outlived their dataset"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_paths_prefixes_reach_every_node_before_its_end() {
        assert_eq!(path_prefixes("<p>"), Some(vec![]));
        assert_eq!(
            path_prefixes("<a>/(<b>|^<c>)/<d>"),
            Some(vec!["<a>".to_owned(), "<a>/(<b>|^<c>)".to_owned()])
        );
        assert_eq!(path_prefixes("<x>|<a>/<b>"), Some(vec!["<a>".to_owned()]));
        assert_eq!(
            path_prefixes("(<a>/<b>)?/<c>"),
            Some(vec!["(<a>/<b>)?".to_owned(), "<a>".to_owned()])
        );
        assert_eq!(
            path_prefixes("!(<a>|<b>)/<c>"),
            Some(vec!["!(<a>|<b>)".to_owned()])
        );
        assert_eq!(path_prefixes("<a/b*>/<c>"), Some(vec!["<a/b*>".to_owned()]));
        assert_eq!(path_prefixes("<a>/<b>*"), None);
        assert_eq!(path_prefixes("^(<a>/<b>)"), None);
    }

    #[test]
    fn a_path_alone_is_a_triple_pattern_and_a_line_is_the_fallback() {
        let path = Ways(vec![Way::Path("<p>".into())]);
        assert_eq!(path.pattern("?f", "?w"), "?f <p> ?w .");
        assert_eq!(
            path.filtered("?f", "?w", "FILTER(?w)"),
            "?f <p> ?w . FILTER(?w)"
        );
        let both = Ways(vec![
            Way::Path("<p>".into()),
            Way::Line("<a>/<g>".into(), "<b>/<g>".into(), None),
        ]);
        assert_eq!(
            both.pattern("?f", "?w"),
            format!(
                "{{ ?f <p> ?w . }} UNION {{ ?f <a>/<g> ?w_1a . ?f <b>/<g> ?w_1b . BIND(<{MAKE_LINE}>(?w_1a, ?w_1b) AS ?w) FILTER NOT EXISTS {{ ?f <p> ?w_1_0 . }} }}"
            )
        );
        assert_eq!(both.path(), Some("<p>"));
        // For some instances only, the line way makes their lines alone.
        let some = both.only("?f", &["<x>".to_owned(), "<y>".to_owned()]);
        assert!(
            some.pattern("?f", "?w")
                .contains("{ VALUES ?f { <x> <y> } ?f <a>/<g> ?w_1a ."),
            "{}",
            some.pattern("?f", "?w")
        );
        assert!(some.pattern("?f", "?w").starts_with("{ ?f <p> ?w . }"));
        // No way left (a window no line meets): no row.
        assert_eq!(Ways(Vec::new()).pattern("?f", "?w"), "{ FILTER(false) }");
    }

    #[test]
    fn later_path_ways_are_for_the_instances_without_a_geometry_before() {
        let shapes: Graph = {
            let ttl = "@prefix sh: <http://www.w3.org/ns/shacl#> . \
                @prefix tts: <http://w3id.org/tripletrail/shapes#> . \
                <s> tts:geometry [ sh:order 1 ; sh:path ( <q> <g> ) ] , [ sh:order 0 ; sh:path <g> ] , \
                  [ sh:order 2 ; tts:lineBetween ( <a> <b> ) ] .";
            let mut g = Graph::new();
            for q in oxigraph::io::RdfParser::from_format(oxigraph::io::RdfFormat::Turtle)
                .with_base_iri("http://x/")
                .unwrap()
                .for_slice(ttl.as_bytes())
            {
                g.insert(&oxigraph::model::Triple::from(q.unwrap()));
            }
            g
        };
        let s = NamedNode::new_unchecked("http://x/s");
        let ways = Ways::of(&shapes, s.as_ref().into()).unwrap();
        assert_eq!(
            ways,
            Ways(vec![
                Way::Path("<http://x/g>".into()),
                Way::Path("<http://x/q>/<http://x/g>".into()),
                Way::Line("<http://x/a>".into(), "<http://x/b>".into(), None),
            ])
        );
        assert!(ways.has_later_paths());
        assert_eq!(ways.path(), Some("<http://x/g>"));
        let text = ways.pattern("?f", "?w");
        assert!(
            text.contains("{ ?f <http://x/q>/<http://x/g> ?w . FILTER NOT EXISTS { ?f <http://x/g> ?w_1_0 . } }"),
            "{text}"
        );
        // Narrowed to a few instances, by name; another instance gets nothing from it.
        let few = Ways(vec![
            Way::Path("<g>".into()),
            Way::Few("<q>/<g>".into(), vec!["<x>".into()]),
        ]);
        assert!(
            few.pattern("?f", "?w")
                .contains("{ VALUES ?f { <x> } ?f <q>/<g> ?w . FILTER NOT EXISTS")
        );
        assert!(few.pattern("<x>", "?w").contains("{ <x> <q>/<g> ?w ."));
        assert!(
            few.pattern("<y>", "?w")
                .contains("{ FILTER(false) FILTER NOT EXISTS")
        );
        assert!(!few.has_later_paths());
    }

    #[test]
    fn a_filtered_path_of_alternatives_is_a_union() {
        let path = Ways(vec![Way::Path(
            "(<p>/<g>|(<q>|^(<r>))/<g>|<a(b)|c>)".into(),
        )]);
        assert_eq!(
            path.filtered("?f", "?w", "FILTER(?w)"),
            "{ ?f <p>/<g> ?w . FILTER(?w) } UNION { ?f (<q>|^(<r>))/<g> ?w . FILTER(?w) } \
             UNION { ?f <a(b)|c> ?w . FILTER(?w) }"
        );
        // Unfiltered, or one alternative, as it is.
        assert_eq!(
            path.pattern("?f", "?w"),
            "?f (<p>/<g>|(<q>|^(<r>))/<g>|<a(b)|c>) ?w ."
        );
        assert_eq!(alternatives("(<p>|<q>)/<g>"), ["(<p>|<q>)/<g>"]);
        assert_eq!(alternatives("(<p>)|(<q>)"), ["(<p>)", "(<q>)"]);
        // Beside a line way, the path's alternatives each keep the filter.
        let both = Ways(vec![
            Way::Path("<p>|<q>".into()),
            Way::Line("<a>".into(), "<b>".into(), None),
        ]);
        let text = both.filtered("?f", "?w", "FILTER(?w)");
        assert!(
            text.starts_with("{ { ?f <p> ?w . FILTER(?w) } UNION { ?f <q> ?w . FILTER(?w) } }"),
            "{text}"
        );
    }

    #[test]
    fn the_first_alternative_with_a_geometry_is_chosen() {
        let path = Ways(vec![Way::Path("<own>|<up>/<own>".into())]);
        // The items: a later alternative for the instances the earlier ones leave without.
        assert_eq!(
            path.chosen("?f", "?w", ""),
            "{ ?f <own> ?w . } UNION { ?f <up>/<own> ?w . \
             FILTER NOT EXISTS { ?f <own> ?w_alt_1_0 . } }"
        );
        // The tiles: each with its rank, then the earlier ones asked about those kept.
        assert_eq!(
            path.ranked("?f", "?w", "FILTER(?w)", "?r"),
            "{ ?f <own> ?w . FILTER(?w) BIND(0 AS ?r) } UNION \
             { ?f <up>/<own> ?w . FILTER(?w) BIND(1 AS ?r) }"
        );
        assert_eq!(path.earlier("?f", 0), None);
        assert_eq!(
            path.earlier("<x>", 1).as_deref(),
            Some("{ <x> <own> ?earlier . }")
        );
        // A second way's ranks are its own.
        let both = Ways(vec![
            Way::Line("<a>".into(), "<b>".into(), None),
            Way::Path("<p>|<q>".into()),
        ]);
        let text = both.ranked("?f", "?w", "", "?r");
        assert!(
            text.contains("BIND(0 AS ?r)") && text.contains("BIND(1025 AS ?r)"),
            "{text}"
        );
        assert_eq!(both.earlier("?f", 1024), None);
        assert_eq!(
            both.earlier("?f", 1025).as_deref(),
            Some("{ ?f <p> ?earlier . }")
        );
    }
}
