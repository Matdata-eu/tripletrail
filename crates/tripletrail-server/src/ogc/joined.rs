//! Property shapes of one path, read as one (#2013).
//!
//! An own shape may say something about a property that a generated shape describes too, such as
//! its `sh:order` alone. A class then has two property shapes of that path, and what the one
//! leaves out (the facet, the type, the unit) the other gives.

use super::{SH, TTS, sparql_path, subject, targets_of};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use tripletrail::oxigraph::model::{
    BlankNode, Graph, NamedNode, NamedOrBlankNode, NamedOrBlankNodeRef, TermRef, Triple,
};

/// The terms that give the unit: a property shape that has one takes neither from another.
const UNITS: [&str; 2] = [
    "http://qudt.org/schema/qudt/hasUnit",
    "https://rinf-describe.matdata.eu/ns#unit",
];

/// `shapes` with one property shape for those of the same path in the node shape of a class.
/// What an own shape says goes before what a generated one says. Property shapes with keys of
/// their own that differ stay apart, and so do computed facets (`tts:select`).
pub(super) fn joined(shapes: &Graph) -> Cow<'_, Graph> {
    let property = NamedNode::new_unchecked(format!("{SH}property"));
    let mut out = Cow::Borrowed(shapes);
    let mut done = HashSet::new();
    for (node, _, _) in targets_of(shapes) {
        if !done.insert(node.clone()) {
            continue;
        }
        for group in groups(shapes, node.as_ref(), &property) {
            let one = NamedOrBlankNode::from(BlankNode::default());
            let mut triples: Vec<Triple> = Vec::new();
            for p in &group {
                let new: Vec<Triple> = shapes
                    .triples_for_subject(p.as_ref())
                    .filter(|t| !triples.iter().any(|has| says(has, t.predicate.as_str())))
                    .map(|t| Triple::new(one.clone(), t.predicate, t.object))
                    .collect();
                triples.extend(new);
            }
            let graph = out.to_mut();
            for p in &group {
                graph.remove(&Triple::new(node.clone(), property.clone(), p.clone()));
            }
            graph.insert(&Triple::new(node.clone(), property.clone(), one));
            graph.extend(triples);
        }
    }
    out
}

/// Whether `has` already says what a triple with `predicate` would.
fn says(has: &Triple, predicate: &str) -> bool {
    let has = has.predicate.as_str();
    has == predicate || (UNITS.contains(&has) && UNITS.contains(&predicate))
}

/// The property shapes of `node` that are to be one, where there are several: the own ones
/// first, then in `sh:order`.
fn groups(
    shapes: &Graph,
    node: NamedOrBlankNodeRef<'_>,
    property: &NamedNode,
) -> Vec<Vec<NamedOrBlankNode>> {
    let value = |p: NamedOrBlankNodeRef<'_>, iri: String| match shapes
        .object_for_subject_predicate(p, &NamedNode::new_unchecked(iri))
    {
        Some(TermRef::Literal(l)) => Some(l.value().to_owned()),
        _ => None,
    };
    let mut of_path: HashMap<String, Vec<(Option<String>, NamedOrBlankNodeRef<'_>)>> =
        HashMap::new();
    for p in shapes
        .objects_for_subject_predicate(node, property)
        .filter_map(subject)
    {
        if value(p, format!("{TTS}select")).is_some() {
            continue;
        }
        let path = shapes
            .object_for_subject_predicate(p, &NamedNode::new_unchecked(format!("{SH}path")))
            .and_then(|t| sparql_path(shapes, t));
        if let Some(path) = path {
            let key = value(p, format!("{TTS}key"));
            of_path.entry(path).or_default().push((key, p));
        }
    }
    let mut out = Vec::new();
    for mut same in of_path.into_values().filter(|same| same.len() > 1) {
        same.sort_by_cached_key(|(_, p)| {
            let name = p.to_string();
            (
                name.starts_with("<urn:tripletrail:shape:"),
                value(*p, format!("{SH}order"))
                    .and_then(|o| o.trim().parse().ok())
                    .unwrap_or(i64::MAX),
                value(*p, format!("{SH}name")),
                name,
            )
        });
        // Those without a key of their own go with the first key of the path.
        let first = same.iter().find_map(|(key, _)| key.clone());
        let mut keyed: Vec<(Option<String>, Vec<NamedOrBlankNode>)> = Vec::new();
        for (key, p) in same {
            let key = key.or_else(|| first.clone());
            match keyed.iter_mut().find(|(k, _)| *k == key) {
                Some((_, group)) => group.push(p.into_owned()),
                None => keyed.push((key, vec![p.into_owned()])),
            }
        }
        out.extend(keyed.into_iter().map(|(_, g)| g).filter(|g| g.len() > 1));
    }
    out
}
