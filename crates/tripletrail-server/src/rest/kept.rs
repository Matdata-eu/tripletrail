//! The REST API's datasets kept from one write to the next (#2245).
//!
//! What a dataset looks like (its keys, their datatypes and what they refer to) comes from the
//! shapes generated from the data, and is made again for each data version: tens of
//! milliseconds, whatever was written. A write through the REST API mostly changes values and
//! not what they look like. [`carry`] sees that from the triples it wrote, and lets the datasets
//! made for the data before it answer for the data after it too. Any other write (a SPARQL
//! update, a load, a REST write of a first value or a second type) has them made again.
//!
//! Only the routes that read and write records use them. Those that describe the datasets (the
//! index, OpenAPI, Search) read the shapes of the data as it is, with its counts and value lists.

use super::write::Plan;
use super::{ApiSet, Field, SETS_KEPT, SetKey, Sets, sets};
use crate::View;
use crate::admin::Entry;
use crate::ogc::DataVersion;
use crate::{HttpError, State};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use tripletrail::oxigraph::model::vocab::rdf;
use tripletrail::oxigraph::model::{
    Graph, NamedNode, NamedNodeRef, NamedOrBlankNode, NamedOrBlankNodeRef, Term, TermRef, Triple,
};
use tripletrail::shapes::Reader;
use tripletrail::store::{Dataset, Store};

/// The shapes that records are checked against ([`super::write::violations`]) and those of them
/// compiled so far, by the node shapes they are for.
pub(crate) struct Checks {
    pub(super) shapes: Graph,
    compiled: Mutex<HashMap<Vec<String>, Arc<tripletrail::shacl::Shapes>>>,
}

impl Checks {
    pub(super) fn compiled(
        &self,
    ) -> MutexGuard<'_, HashMap<Vec<String>, Arc<tripletrail::shacl::Shapes>>> {
        lock(&self.compiled)
    }

    /// Roughly the bytes they hold: a compiled shape is about the size of its triples.
    pub(crate) fn bytes(&self) -> usize {
        self.shapes.len() * 256 * (1 + lock(&self.compiled).len())
    }
}

/// The [`Checks`] of a dataset, kept as its datasets are.
pub(crate) type CheckCache = HashMap<SetKey, (DataVersion, Arc<Checks>)>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the REST API's datasets are kept for, besides the data version.
fn key(view: &View) -> SetKey {
    let profiles = crate::shapes::asked_profiles(Reader::RestApi)
        .into_iter()
        .map(NamedNode::into_string)
        .collect();
    (view.fingerprint(), Reader::RestApi.name(), profiles)
}

/// The datasets to read and write records with, and the data version they are right for.
pub(super) fn record_sets(
    state: &State,
    entry: &Entry,
    view: &View,
) -> Result<(Sets, Option<DataVersion>), HttpError> {
    let version = crate::ogc::data_version_for(state, entry, view);
    if let Some(version) = version
        && super::PREVIEW.with(|p| p.borrow().is_none())
        && let Some((of, sets)) = lock(&entry.readers.carried).get(&key(view))
        && *of == version
    {
        return Ok((Arc::clone(sets), Some(version)));
    }
    Ok((sets(state, entry, view)?, version))
}

/// The shapes to check records against, made by `make` when none are kept for the data as it is.
pub(super) fn checks(
    state: &State,
    entry: &Entry,
    view: &View,
    make: impl FnOnce() -> Result<Graph, HttpError>,
) -> Result<Arc<Checks>, HttpError> {
    let version = crate::ogc::data_version_for(state, entry, view);
    let key = key(view);
    if let Some(version) = version
        && let Some((of, checks)) = lock(&entry.readers.checks).get(&key)
        && *of == version
    {
        return Ok(Arc::clone(checks));
    }
    let made = Arc::new(Checks {
        shapes: make()?,
        compiled: Mutex::default(),
    });
    if let Some(version) = version {
        let mut cache = lock(&entry.readers.checks);
        if cache.len() >= SETS_KEPT && !cache.contains_key(&key) {
            cache.clear();
        }
        cache.insert(key, (version, Arc::clone(&made)));
    }
    Ok(made)
}

/// After the write of `plans` (each with its dataset): keeps `sets`, which were right for the
/// data at `before`, for the data as it is now, when that write is the only one since and changed
/// nothing they say. The caller holds the dataset's REST write lock.
pub(super) fn carry(
    state: &State,
    entry: &Entry,
    view: &View,
    sets: &Sets,
    before: Option<DataVersion>,
    plans: &[(&ApiSet, &Plan)],
) {
    let (Some(before), Some(now)) = (before, crate::ogc::data_version(state, entry)) else {
        return;
    };
    // The data as the caller sees it is all the data there is, and nothing follows from it.
    let Dataset::TripleTrail(store) = entry.engine.store() else {
        return;
    };
    if now != (before.0 + 1, before.1)
        || view.fingerprint().is_some()
        || entry.engine.kept_entailment().is_some()
        || !plans
            .iter()
            .all(|(set, p)| looks_the_same(store, sets, set, p))
    {
        return;
    }
    let key = key(view);
    if let Some((of, _)) = lock(&entry.readers.checks).get_mut(&key)
        && *of == before
    {
        *of = now;
    }
    let mut cache = lock(&entry.readers.carried);
    if cache.len() >= SETS_KEPT && !cache.contains_key(&key) {
        cache.clear();
    }
    cache.insert(key, (now, Arc::clone(sets)));
}

/// Vocabularies whose terms say something about classes, properties or shapes.
const SCHEMA: [&str; 5] = [
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#",
    "http://www.w3.org/2000/01/rdf-schema#",
    "http://www.w3.org/2002/07/owl#",
    "http://www.w3.org/ns/shacl#",
    tripletrail::shapes::TTS,
];

fn of_schema(iri: &str) -> bool {
    SCHEMA.iter().any(|ns| iri.starts_with(ns))
        && !matches!(
            iri,
            "http://www.w3.org/2000/01/rdf-schema#label"
                | "http://www.w3.org/2000/01/rdf-schema#comment"
                | "http://www.w3.org/2000/01/rdf-schema#seeAlso"
        )
}

/// What a value is, as far as the generated shapes tell it: its datatype, the classes of a
/// resource, or a blank node.
fn kind_of(store: &Store, value: TermRef<'_>) -> Vec<String> {
    match value {
        TermRef::Literal(l) => vec![format!("\"{}", l.datatype().as_str())],
        TermRef::BlankNode(_) => vec!["_".to_owned()],
        TermRef::NamedNode(n) => types(store, n.into())
            .into_iter()
            .map(NamedNode::into_string)
            .collect(),
        #[allow(unreachable_patterns)]
        _ => vec!["?".to_owned()],
    }
}

fn types(store: &Store, of: NamedOrBlankNodeRef<'_>) -> Vec<NamedNode> {
    let mut types: Vec<NamedNode> = store
        .quads_for_pattern(Some(of), Some(rdf::TYPE), None, None)
        .filter_map(|q| match q.object {
            Term::NamedNode(c) => Some(c),
            _ => None,
        })
        .collect();
    types.sort_unstable();
    types.dedup();
    types
}

/// Whether the shapes generated from the data after `plan` say the same of the keys of every
/// class as before it. In doubt, no: they are then made again.
fn looks_the_same(store: &Store, sets: &[ApiSet], set: &ApiSet, plan: &Plan) -> bool {
    let removed = plan.removed();
    let removed: Vec<&Triple> = removed.iter().map(|(_, t)| t).collect();
    let added: Vec<&Triple> = plan.added().iter().collect();
    let named = NamedOrBlankNodeRef::from(plan.named.as_ref());
    let any = |s: Option<NamedOrBlankNodeRef<'_>>,
               p: Option<NamedNodeRef<'_>>,
               o: Option<TermRef<'_>>| {
        store.quads_for_pattern(s, p, o, None).next().is_some()
    };
    // The record itself is no class: its name would be one of the API's.
    if any(None, Some(rdf::TYPE), Some(plan.named.as_ref().into())) {
        return false;
    }
    // The classes it is or was of; those of other datasets have the same values.
    let mut classes = types(store, named);
    let is_type = |t: &&&Triple| t.subject.as_ref() == named && t.predicate == rdf::TYPE;
    let of_type = |all: &[&Triple]| -> Vec<Term> {
        let mut types: Vec<Term> = all
            .iter()
            .filter(is_type)
            .map(|t| t.object.clone())
            .collect();
        types.sort_by_key(ToString::to_string);
        types
    };
    if of_type(&removed) != of_type(&added) {
        // A record that is new or gone. What links to it now links to another kind of resource.
        if of_type(&removed)
            .into_iter()
            .chain(of_type(&added))
            .any(|t| t != Term::from(set.class.clone()))
            || any(None, None, Some(plan.named.as_ref().into()))
            || !any(None, Some(rdf::TYPE), Some(set.class.as_ref().into()))
        {
            return false;
        }
        classes.push(set.class.clone());
    }
    classes.sort_unstable();
    classes.dedup();
    // Triples of other subjects: the blank nodes below the record, such as a geometry, put in the
    // place of others like them.
    let below = |all: &[&Triple]| -> Vec<(String, Vec<String>)> {
        let mut below: Vec<_> = all
            .iter()
            .filter(|t| t.subject.as_ref() != named)
            .map(|t| {
                (
                    format!(
                        "{} {}",
                        matches!(t.subject, NamedOrBlankNode::BlankNode(_)),
                        t.predicate
                    ),
                    kind_of(store, t.object.as_ref()),
                )
            })
            .collect();
        below.sort_unstable();
        below
    };
    if below(&removed) != below(&added) {
        return false;
    }
    let mut by_predicate: BTreeMap<&str, (Vec<TermRef<'_>>, Vec<TermRef<'_>>)> = BTreeMap::new();
    for (all, is_added) in [(&removed, false), (&added, true)] {
        for t in all {
            if t.subject.as_ref() == named && t.predicate != rdf::TYPE {
                let of = by_predicate.entry(t.predicate.as_str()).or_default();
                if is_added { &mut of.1 } else { &mut of.0 }.push(t.object.as_ref());
            }
        }
    }
    for class in &classes {
        // Without records before it, the class got its generated shape with this one.
        let Some(set) = sets.iter().find(|s| s.class == *class) else {
            return false;
        };
        if set.instances.unwrap_or(0) == 0 || of_schema(class.as_str()) {
            return false;
        }
        for (predicate, (removed, added)) in &by_predicate {
            let field = set
                .fields
                .iter()
                .find(|f| matches!(&f.predicate, Some((p, false)) if p.as_str() == *predicate));
            if of_schema(predicate)
                || !field.is_some_and(|f| same_key(store, set, f, named, removed, added))
            {
                return false;
            }
        }
    }
    true
}

/// Whether the key `field` of `set` is the same after `removed` gave way to `added` in the record
/// `named`.
fn same_key(
    store: &Store,
    set: &ApiSet,
    field: &Field,
    named: NamedOrBlankNodeRef<'_>,
    removed: &[TermRef<'_>],
    added: &[TermRef<'_>],
) -> bool {
    let Some((predicate, _)) = &field.predicate else {
        return false;
    };
    // Its values are of one kind, and the new ones are of it.
    let kinds = |values: &[TermRef<'_>]| {
        let mut kinds: Vec<_> = values.iter().map(|v| kind_of(store, *v)).collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    };
    let fits = |value: &TermRef<'_>| match value {
        TermRef::Literal(l) => {
            !field.iri && field.datatype.as_ref().is_some_and(|d| *d == l.datatype())
        }
        TermRef::NamedNode(n) => field
            .class
            .as_ref()
            .is_some_and(|c| types(store, (*n).into()).contains(c)),
        _ => false,
    };
    if !field.several.is_empty()
        || !(removed.iter().chain(added).all(fits) || kinds(removed) == kinds(added))
    {
        return false;
    }
    // One value or several, as before.
    let after = store
        .quads_for_pattern(Some(named), Some(predicate.as_ref()), None, None)
        .count();
    let before = (after + removed.len()).saturating_sub(added.len());
    if (after > 1) != (before > 1) {
        return false;
    }
    // A first value may bring the key its generated shape, and with the last one it goes.
    if after > 0 && before > 0 {
        return true;
    }
    if after > 0 && !field.generated {
        return false;
    }
    after > 0
        || before == 0
        || store
            .quads_for_pattern(None, Some(predicate.as_ref()), None, None)
            .take(1000)
            .any(|q| types(store, q.subject.as_ref()).contains(&set.class))
}
