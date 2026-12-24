//! The coordinate system a class keeps its geometries in, for a geometry written to a record
//! that has none yet (#1747): the one they all are in, or WGS 84 when they are in several, or
//! there are none.
//!
//! Telling it takes reading every geometry of the class (seconds for a million). So the
//! spatial index is asked first: when all it holds is in one system, one geometry of the class
//! tells. Otherwise the answer is kept, and followed through the commits after it by what they
//! changed.

use crate::admin::Entry;
use crate::ogc::{run, try_each_row};
use crate::{HttpError, View};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use tripletrail::geo::{Crs, WKT_LITERAL, parse_wkt_literal_uncached};
use tripletrail::oxigraph::model::{
    NamedNode, NamedNodeRef, NamedOrBlankNode, NamedOrBlankNodeRef, Term, vocab::rdf,
};
use tripletrail::store::{Dataset, Store, TermId};

/// Most answers kept per dataset: one per class and set of grants.
const KEPT: usize = 1024;

/// Most geometries in another system looked up one by one before the class is read again.
const MAX_OTHERS: usize = 16;

/// What the geometries of a class are in, as far as it was read.
#[derive(Clone, Debug, PartialEq)]
enum Found {
    None,
    One(Crs),
    /// Two geometries in different systems: as long as the class has both, it has several.
    Several(Box<[Term; 2]>),
}

impl Found {
    fn crs(&self) -> Crs {
        match self {
            Found::One(crs) => crs.clone(),
            Found::None | Found::Several(_) => Crs::Crs84,
        }
    }
}

/// The answers of a dataset, by the class's pattern and the caller's grants, with the
/// [`Store::generation`] each is known to hold for.
#[derive(Default)]
pub(crate) struct ClassCrss(Mutex<HashMap<ClassKey, (u64, Found)>>);

/// A class's pattern with its geometries, and a set of grants' fingerprint.
type ClassKey = (String, Option<u64>);

/// The class's features and the way to their geometries.
pub(crate) struct Geometries<'a> {
    pub(crate) class: &'a NamedNode,
    /// The pattern that binds `?f` to the features.
    pub(crate) members: String,
    /// The one or two predicates from a feature to its geometry literal.
    pub(crate) steps: &'a [NamedNode],
}

impl Geometries<'_> {
    fn pattern(&self, geometry: &str) -> String {
        let way: Vec<String> = self.steps.iter().map(ToString::to_string).collect();
        format!("{} ?f {} {geometry} .", self.members, way.join("/"))
    }

    /// The system a new geometry of the class is written in, of the geometries `view` sees.
    pub(crate) fn crs(
        &self,
        entry: &Entry,
        timeout: Option<Duration>,
        view: &View,
    ) -> Result<Crs, HttpError> {
        let Dataset::TripleTrail(store) = entry.engine.store() else {
            return Ok(self.read(entry, timeout, view)?.crs());
        };
        let kept = &entry.map.ogc.class_crss.0;
        let key = (self.pattern("?w"), view.fingerprint());
        // Read before the geometries: what a write changes meanwhile is looked at next time.
        let now = store.generation();
        let before = kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned();
        let found = match before {
            Some((at, found)) if at == now => return Ok(found.crs()),
            Some((at, found)) if self.holds(entry, store, &found, at, now, timeout, view)? => found,
            _ => self.read(entry, timeout, view)?,
        };
        let crs = found.crs();
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() >= KEPT && !kept.contains_key(&key) {
            kept.clear();
        }
        kept.insert(key, (now, found));
        Ok(crs)
    }

    /// Reads the class's geometries until the answer is known.
    fn read(
        &self,
        entry: &Entry,
        timeout: Option<Duration>,
        view: &View,
    ) -> Result<Found, HttpError> {
        let query = format!("SELECT ?w WHERE {{ {} }}", self.pattern("?w"));
        let Some(geometry) = self.any(entry, timeout, view)? else {
            return Ok(Found::None);
        };
        if let Some(geom) = parse_wkt_literal_uncached(&geometry)
            && self.all_in(entry, &geom.crs)
        {
            return Ok(Found::One(geom.crs.clone()));
        }
        let mut first: Option<(Crs, Term)> = None;
        let mut second: Option<Term> = None;
        let read = try_each_row(entry, &query, timeout, view, |row| {
            let Some(Some(term)) = row.first() else {
                return Ok(());
            };
            match &first {
                Some((crs, _)) if written_crs(term).as_ref() == Some(crs) => return Ok(()),
                _ => {}
            }
            let Some(geom) = parse_wkt_literal_uncached(term) else {
                return Ok(());
            };
            match &first {
                None => first = Some((geom.crs.clone(), term.clone())),
                Some((crs, _)) if *crs != geom.crs => {
                    second = Some(term.clone());
                    // Ends the query: not an answer, see below.
                    return Err(HttpError(500, "The class has several systems".to_owned()));
                }
                Some(_) => {}
            }
            Ok(())
        });
        if second.is_none() {
            read?;
        }
        Ok(match (first, second) {
            (None, _) => Found::None,
            (Some((crs, _)), None) => Found::One(crs),
            (Some((_, a)), Some(b)) => Found::Several(Box::new([a, b])),
        })
    }

    /// Whether the spatial index, when it is built, tells that every geometry of the dataset is
    /// in `crs`. It does not tell the geographic systems apart, which matters only when the
    /// class's first geometry is not in WGS 84: several of them give WGS 84 too.
    fn all_in(&self, entry: &Entry, crs: &Crs) -> bool {
        let Some(last) = self.steps.last() else {
            return false;
        };
        (*crs == Crs::Crs84 || !crs.is_geographic())
            && entry.engine.spatial_index_ready()
            && entry.engine.spatial_index().is_ok_and(|index| {
                index.predicates().covers(last.as_str())
                    && index.spaces().iter().all(|(c, _)| c == crs)
            })
    }

    /// Whether `found`, true at generation `from`, still is at `to`.
    #[allow(clippy::too_many_arguments)]
    fn holds(
        &self,
        entry: &Entry,
        store: &Store,
        found: &Found,
        from: u64,
        to: u64,
        timeout: Option<Duration>,
        view: &View,
    ) -> Result<bool, HttpError> {
        match found {
            Found::None => Ok(false),
            Found::One(crs) => {
                // The last one may be gone: a class without geometries has no system.
                if !self
                    .any(entry, timeout, view)?
                    .is_some_and(|g| parse_wkt_literal_uncached(&g).is_some())
                {
                    return Ok(false);
                }
                let Some(others) = self.others_touched(store, crs, from, to) else {
                    return Ok(false);
                };
                for geometry in &others {
                    if self.has(entry, geometry, timeout, view)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Found::Several(two) => Ok(self.has(entry, &two[0], timeout, view)?
                && self.has(entry, &two[1], timeout, view)?),
        }
    }

    /// One geometry of the class, as `view` sees the data. With `LIMIT`, or the query joins all
    /// of them before its first row.
    fn any(
        &self,
        entry: &Entry,
        timeout: Option<Duration>,
        view: &View,
    ) -> Result<Option<Term>, HttpError> {
        let query = format!("SELECT ?w WHERE {{ {} }} LIMIT 1", self.pattern("?w"));
        let rows = run(entry, &query, timeout, view)?;
        Ok(rows.into_iter().flatten().flatten().next())
    }

    /// Whether a feature of the class has this geometry, as `view` sees the data.
    fn has(
        &self,
        entry: &Entry,
        geometry: &Term,
        timeout: Option<Duration>,
        view: &View,
    ) -> Result<bool, HttpError> {
        let query = format!(
            "SELECT ?f WHERE {{ {} }} LIMIT 1",
            self.pattern(&geometry.to_string())
        );
        Ok(!run(entry, &query, timeout, view)?.is_empty())
    }

    /// The geometries in another system than `crs` that the commits after `from`, up to `to`,
    /// can have brought to the class: those that hang off a quad they changed. `None` when that
    /// is not known, or they are many: the class is then read again.
    fn others_touched(&self, store: &Store, crs: &Crs, from: u64, to: u64) -> Option<Vec<Term>> {
        let changed = store.changed_between(from, to)?;
        // The ids are looked up in a snapshot: a compaction gives every term a new one, and
        // also a generation that `changed_between` knows nothing of.
        let snapshot = store.snapshot();
        store.changed_between(to, snapshot.generation()?)?;
        let id = |n: NamedNodeRef<'_>| snapshot.term_id(n.into()).map(|t| t.0);
        let (last, first) = self.steps.split_last()?;
        let (last_id, first_id) = (
            id(last.as_ref()),
            first.first().and_then(|p| id(p.as_ref())),
        );
        let (type_id, class_id) = (id(rdf::TYPE), id(self.class.as_ref()));
        let other = |geometry: &Term| match written_crs(geometry) {
            Some(written) if written == *crs => false,
            _ => parse_wkt_literal_uncached(geometry).is_some_and(|g| g.crs != *crs),
        };
        let objects = |s: NamedOrBlankNodeRef<'_>, p: &NamedNode| -> Vec<Term> {
            snapshot
                .quads_for_pattern(Some(s), Some(p.as_ref()), None, None)
                .map(|q| q.object)
                .collect::<Vec<Term>>()
        };
        let mut others = Vec::new();
        for [s, p, o] in changed {
            let p = Some(p);
            let is_type = p == type_id;
            if p != last_id && p != first_id && !(is_type && self.may_join(Some(o), class_id)) {
                continue;
            }
            let geometries = if p == last_id {
                vec![snapshot.term(TermId(o)).ok()?]
            } else {
                let holders = if is_type {
                    let s = node(snapshot.term(TermId(s)).ok()?)?;
                    match first.first() {
                        None => vec![Term::from(s)],
                        Some(p) => objects(s.as_ref(), p),
                    }
                } else {
                    vec![snapshot.term(TermId(o)).ok()?]
                };
                let mut out = Vec::new();
                for holder in holders.into_iter().filter_map(node) {
                    out.extend(objects(holder.as_ref(), last));
                }
                out
            };
            others.extend(geometries.into_iter().filter(other));
            if others.len() > MAX_OTHERS {
                return None;
            }
        }
        Some(others)
    }

    /// Whether a changed type can bring a feature to the class: the class itself, or one whose
    /// instances the class leaves out.
    fn may_join(&self, object: Option<u64>, class: Option<u64>) -> bool {
        object == class || self.members.contains("MINUS")
    }
}

/// The systems seen in geometries read one by one.
#[derive(Default)]
pub(crate) struct Seen {
    first: Option<Crs>,
    several: bool,
}

impl Seen {
    pub(crate) fn add(&mut self, geometry: &Term) {
        if self.several || (self.first.is_some() && written_crs(geometry) == self.first) {
            return;
        }
        let Some(geom) = parse_wkt_literal_uncached(geometry) else {
            return;
        };
        match &self.first {
            None => self.first = Some(geom.crs.clone()),
            Some(crs) => self.several = *crs != geom.crs,
        }
    }

    /// The one system they are in (WGS 84 when there are none), or `None` for several.
    pub(crate) fn one(self) -> Option<Crs> {
        (!self.several).then(|| self.first.unwrap_or(Crs::Crs84))
    }
}

/// The CRS a WKT literal names, without reading its coordinates (it may not be a geometry).
fn written_crs(term: &Term) -> Option<Crs> {
    let Term::Literal(l) = term else { return None };
    if l.datatype() != WKT_LITERAL {
        return None;
    }
    Some(match l.value().trim_start().strip_prefix('<') {
        Some(rest) => Crs::from_iri(rest.split_once('>')?.0),
        None => Crs::Crs84,
    })
}

fn node(term: Term) -> Option<NamedOrBlankNode> {
    match term {
        Term::NamedNode(n) => Some(n.into()),
        Term::BlankNode(b) => Some(b.into()),
        _ => None,
    }
}
