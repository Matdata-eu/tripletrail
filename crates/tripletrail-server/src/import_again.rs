//! A file imported a second time (#2416): what of it the dataset has already with other values,
//! and a write that puts the file's values in their place.
//!
//! The file's triples are read one at a time and compared with the target graph alone, a scan
//! of the graph for each resource. A *record* is a resource that the file gives a class. A value
//! is told by its resource, its property and its language: `rdfs:label "Gand"@fr` says nothing
//! about `"Gent"@nl`. The classes of a record and the files it came from
//! (`prov:wasDerivedFrom`) add up and are never replaced.

use crate::HttpError;
use crate::rest::write::orphans;
use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::time::{Duration, Instant};
use tripletrail::oxigraph::model::vocab::rdf;
use tripletrail::oxigraph::model::{
    BlankNode, GraphName, NamedNode, NamedOrBlankNode, Quad, Term, Triple,
};
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::store::Dataset;
use tripletrail::{Engine, Error};

/// How long a comparison looks at most: with a file too long for it, the counts are of its first
/// part.
pub(crate) const AT_MOST: Duration = Duration::from_secs(10);
/// The most records, and values, that a comparison counts: they are kept by a hash of 8 bytes.
const MOST: usize = 5_000_000;
/// The most values of a resource that are read at once; of one with more, those of a property.
const HUB: usize = 1000;
const DERIVED: &str = "http://www.w3.org/ns/prov#wasDerivedFrom";

/// What a file brings that the graph has already.
#[derive(Default)]
pub(crate) struct Compared {
    /// The records of the file that the graph has.
    pub(crate) existing: usize,
    /// The values that adding the file would leave beside another one.
    pub(crate) differing: usize,
    /// The links to blank nodes, such as nested objects without an id, that a record has already.
    /// They can't be compared: adding the file puts new ones beside them.
    pub(crate) unnamed: usize,
    /// Whether the whole file was compared.
    pub(crate) complete: bool,
    /// The graph has no triples at all.
    pub(crate) empty: bool,
}

/// The properties of a resource with their values.
type Values = Vec<(NamedNode, Term)>;

/// What the graph has of the resources of the file, looked up as the file's triples pass.
struct Held<'a> {
    store: &'a Dataset,
    graph: &'a GraphName,
    hasher: RandomState,
    /// The resource looked up last, with its values unless it has too many.
    last: Option<(NamedNode, Option<Values>)>,
}

fn language(t: &Term) -> Option<&str> {
    match t {
        Term::Literal(l) => l.language(),
        _ => None,
    }
}

impl<'a> Held<'a> {
    fn new(store: &'a Dataset, graph: &'a GraphName) -> Self {
        Self {
            store,
            graph,
            hasher: RandomState::new(),
            last: None,
        }
    }

    fn look(&mut self, s: &NamedNode) -> Result<(), Error> {
        if self.last.as_ref().is_some_and(|(l, _)| l == s) {
            return Ok(());
        }
        let mut values = Some(Vec::new());
        for q in self.store.quads_for_pattern(
            Some(s.as_ref().into()),
            None,
            None,
            Some(self.graph.as_ref()),
        ) {
            let q = q?;
            match &mut values {
                Some(v) if v.len() < HUB => v.push((q.predicate, q.object)),
                _ => {
                    values = None;
                    break;
                }
            }
        }
        self.last = Some((s.clone(), values));
        Ok(())
    }

    /// Whether the graph says anything of `s`.
    fn has(&mut self, s: &NamedNode) -> Result<bool, Error> {
        self.look(s)?;
        Ok(!matches!(&self.last, Some((_, Some(v))) if v.is_empty()))
    }

    /// The values that `s` has of the property of a new value `o`, in its language.
    fn values(&mut self, s: &NamedNode, p: &NamedNode, o: &Term) -> Result<Vec<Term>, Error> {
        self.look(s)?;
        let lang = language(o);
        match &self.last {
            Some((_, Some(values))) => Ok(values
                .iter()
                .filter(|(q, v)| q == p && language(v) == lang)
                .map(|(_, v)| v.clone())
                .collect()),
            _ => {
                let mut out = Vec::new();
                for q in self.store.quads_for_pattern(
                    Some(s.as_ref().into()),
                    Some(p.as_ref()),
                    None,
                    Some(self.graph.as_ref()),
                ) {
                    let q = q?;
                    if language(&q.object) == lang {
                        out.push(q.object);
                    }
                }
                Ok(out)
            }
        }
    }

    /// Whether `s` has another value of `p` in the language of `o`, and not `o` itself.
    fn differs(&mut self, s: &NamedNode, p: &NamedNode, o: &Term) -> Result<bool, Error> {
        self.look(s)?;
        if let Some((_, Some(_))) = &self.last {
            let values = self.values(s, p, o)?;
            return Ok(!values.is_empty() && !values.contains(o));
        }
        let mut same = self.store.quads_for_pattern(
            Some(s.as_ref().into()),
            Some(p.as_ref()),
            Some(o.as_ref()),
            Some(self.graph.as_ref()),
        );
        if same.next().transpose()?.is_some() {
            return Ok(false);
        }
        for q in self.store.quads_for_pattern(
            Some(s.as_ref().into()),
            Some(p.as_ref()),
            None,
            Some(self.graph.as_ref()),
        ) {
            if language(&q?.object) == language(o) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn key(&self, s: &NamedNode, p: &NamedNode, o: &Term) -> u64 {
        self.hasher.hash_one((s, p, language(o)))
    }
}

/// Whether values of `p` add up, so that a file never replaces them.
fn adds_up(p: &NamedNode) -> bool {
    *p == rdf::TYPE || p.as_str() == DERIVED
}

fn triples(
    engine: &Engine,
    construct: &str,
) -> Result<impl Iterator<Item = Result<Triple, Error>>, Error> {
    let QueryResults::Graph(triples) = engine.query(construct)? else {
        return Err(Error::Request(
            "The mapping is a CONSTRUCT query".to_owned(),
        ));
    };
    Ok(triples.map(|t| t.map_err(Error::from)))
}

/// Compares what `construct` makes, run on `engine`, with `graph`. `typed`: the query gives its
/// records a class; without one, every resource is a record.
pub(crate) fn compare(
    engine: &Engine,
    construct: &str,
    typed: bool,
    graph: &GraphName,
    at_most: Duration,
) -> Result<Compared, HttpError> {
    let store = engine.store();
    let mut out = Compared {
        complete: true,
        ..Compared::default()
    };
    // A graph without triples has nothing to compare with, however long the file is.
    match store
        .quads_for_pattern(None, None, None, Some(graph.as_ref()))
        .next()
    {
        None => {
            out.empty = true;
            return Ok(out);
        }
        Some(q) => {
            q.map_err(Error::from)?;
        }
    }
    let started = Instant::now();
    let (engine, _deadline) = crate::with_deadline(engine, Some(at_most));
    let mut held = Held::new(store, graph);
    let (mut records, mut differing, mut unnamed) = (
        HashSet::<u64>::new(),
        HashSet::<u64>::new(),
        HashSet::<u64>::new(),
    );
    let mut walk = || -> Result<bool, Error> {
        for t in triples(&engine, construct)? {
            let t = t?;
            if started.elapsed() >= at_most
                || records.len() + differing.len() + unnamed.len() >= MOST
            {
                return Ok(false);
            }
            let NamedOrBlankNode::NamedNode(s) = &t.subject else {
                continue;
            };
            if (!typed || t.predicate == rdf::TYPE) && held.has(s)? {
                records.insert(held.hasher.hash_one(s));
            }
            if adds_up(&t.predicate) {
                continue;
            }
            if !held.differs(s, &t.predicate, &t.object)? {
                continue;
            }
            let key = held.key(s, &t.predicate, &t.object);
            if matches!(t.object, Term::BlankNode(_)) {
                unnamed.insert(key);
            } else {
                differing.insert(key);
            }
        }
        Ok(true)
    };
    match walk() {
        Ok(complete) => out.complete = complete,
        // Stopped by the time of the comparison itself.
        Err(_) if started.elapsed() >= at_most => out.complete = false,
        Err(e) => return Err(e.into()),
    }
    out.existing = records.len();
    out.differing = differing.len();
    out.unnamed = unnamed.len();
    Ok(out)
}

/// Writes what `construct` makes, run on `engine`, into `graph` in one transaction, in place of
/// the values that the graph has of the same resources and properties. The blank nodes that
/// only those values linked to go with them.
pub(crate) fn replace(engine: &Engine, construct: &str, graph: &GraphName) -> Result<(), Error> {
    let store = engine.store();
    let mut held = Held::new(store, graph);
    let mut seen = HashSet::<u64>::new();
    let mut changes = |t: Triple| -> Result<Vec<(bool, Quad)>, Error> {
        let mut out = Vec::new();
        if let NamedOrBlankNode::NamedNode(s) = &t.subject
            && !adds_up(&t.predicate)
            && held.has(s)?
            // At the first value of a property its old ones go; the file's others come after.
            && seen.insert(held.key(s, &t.predicate, &t.object))
        {
            let gone: Vec<Triple> = held
                .values(s, &t.predicate, &t.object)?
                .into_iter()
                .filter(|o| *o != t.object)
                .map(|o| Triple::new(s.clone(), t.predicate.clone(), o))
                .collect();
            let blanks: Vec<BlankNode> = gone
                .iter()
                .filter_map(|t| match &t.object {
                    Term::BlankNode(b) => Some(b.clone()),
                    _ => None,
                })
                .collect();
            let links: Vec<(GraphName, Triple)> =
                gone.into_iter().map(|t| (graph.clone(), t)).collect();
            if !blanks.is_empty() {
                let (below, _) = orphans(store, s, &links, blanks, &|g| g == graph.as_ref())
                    .map_err(|e| Error::Request(e.1))?;
                out.extend(below.into_iter().map(|(g, t)| (false, t.in_graph(g))));
            }
            out.extend(links.into_iter().map(|(g, t)| (false, t.in_graph(g))));
        }
        out.push((true, t.in_graph(graph.clone())));
        Ok(out)
    };
    let file = triples(engine, construct)?;
    engine.try_change_quads(file.flat_map(|t| match t.and_then(&mut changes) {
        Ok(quads) => quads.into_iter().map(Ok).collect::<Vec<_>>(),
        Err(e) => vec![Err(e)],
    }))
}
