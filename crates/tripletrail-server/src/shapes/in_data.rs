//! `/{ds}/data-shape?shape=IRI` (#1512): one node shape that a graph of the data holds, changed
//! where it is. `GET` says which graph holds it, whether the caller may change it, and what of
//! it other shapes share, with an `ETag`; without `shape`, it says so of every shape. `PATCH`
//! takes `{"changes": [...], "properties": [...]}` as `POST …/shapes/edit` does and writes what they change to that
//! graph, in one commit. It is a write of the dataset, so graph access, quotas and the audit
//! log apply as to any other.

use super::edit;
use crate::admin::Entry;
use crate::{HttpError, Params, Reply, State, View};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use tripletrail::ReadableGraphs;
use tripletrail::data_shapes::DataShape;
use tripletrail::oxigraph::model::{
    Graph, GraphNameRef, NamedNode, NamedOrBlankNode, TermRef, Triple,
};
use tripletrail::shapes;

/// What the caller may write, once the dataset takes its writes at all.
pub(crate) struct Rights<'a> {
    pub(crate) writable: Option<&'a ReadableGraphs>,
    pub(crate) deletable: Option<&'a ReadableGraphs>,
}

impl Rights<'_> {
    fn adds(&self, g: GraphNameRef<'_>) -> bool {
        self.writable.is_none_or(|w| w.contains(g))
    }
    fn removes(&self, g: GraphNameRef<'_>) -> bool {
        self.adds(g) && self.deletable.is_none_or(|d| d.contains(g))
    }
}

/// The graph as a message names it.
fn graph_text(graph: Option<&NamedNode>) -> String {
    graph.map_or_else(
        || "the default graph".to_owned(),
        |g| format!("the graph {}", g.as_str()),
    )
}

fn graph_ref(graph: Option<&NamedNode>) -> GraphNameRef<'_> {
    graph.map_or(GraphNameRef::DefaultGraph, |g| {
        GraphNameRef::NamedNode(g.as_ref())
    })
}

/// The graphs that hold a shape (`None`: the default graph).
type Homes = BTreeSet<Option<NamedNode>>;

/// The shape asked for, if one is.
fn asked(params: &Params) -> Result<Option<NamedNode>, HttpError> {
    if let Some((name, _)) = params.0.iter().find(|(n, _)| n != "shape") {
        return Err(HttpError::bad_request(format!(
            "Unknown parameter {name}: this resource takes shape"
        )));
    }
    params
        .get("shape")
        .map(|shape| {
            NamedNode::new(shape).map_err(|e| HttpError::bad_request(format!("shape {shape}: {e}")))
        })
        .transpose()
}

/// The graphs that hold `shape`, as far as the caller may read them.
fn homes_of(entry: &Entry, view: &View, shape: &NamedNode) -> Result<Homes, HttpError> {
    entry
        .engine
        .data_shapes_of(view.graphs.as_ref(), None)?
        .homes
        .get(shape)
        .cloned()
        .ok_or_else(|| HttpError(404, format!("No node shape {shape} in the data")))
}

fn several(shape: &NamedNode) -> String {
    format!("{shape} is in several graphs: change it by writing the data")
}

/// The `ETag` of a shape: its triples in its graph, and what of it is shared.
fn tag(held: &DataShape) -> String {
    let mut triples: Vec<String> = held.triples.iter().map(|t| t.to_string()).collect();
    triples.sort_unstable();
    let mut shared: Vec<(String, &BTreeSet<String>)> = held
        .shared
        .iter()
        .map(|(n, by)| (n.to_string(), by))
        .collect();
    shared.sort_unstable();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (&held.graph, triples, shared).hash(&mut hasher);
    format!("\"{:016x}\"", hasher.finish())
}

fn reply(value: &Value, tag: Option<String>) -> Reply {
    let mut reply = crate::json_reply(200, value);
    if let Some(tag) = tag {
        reply.headers.push(("ETag", tag));
    }
    reply
}

/// `GET`: the shape asked for, or every named one the caller reads as `{"shapes": [...]}`.
/// `refused` says why the dataset takes no write of the caller's, when it takes none.
pub(crate) fn read(
    entry: &Entry,
    params: &Params,
    view: &View,
    rights: &Rights<'_>,
    refused: Option<&str>,
) -> Result<Reply, HttpError> {
    if let Some(shape) = asked(params)? {
        let homes = homes_of(entry, view, &shape)?;
        let answer = described(entry, view, rights, refused, &shape, &homes);
        let tag = answer["etag"].as_str().map(str::to_owned);
        return Ok(reply(&answer, tag));
    }
    let shapes: Vec<Value> = entry
        .engine
        .data_shapes_of(view.graphs.as_ref(), None)?
        .homes
        .iter()
        .map(|(shape, homes)| described(entry, view, rights, refused, shape, homes))
        .collect();
    Ok(reply(&json!({ "shapes": shapes }), None))
}

/// One shape as `GET` answers it.
fn described(
    entry: &Entry,
    view: &View,
    rights: &Rights<'_>,
    refused: Option<&str>,
    shape: &NamedNode,
    homes: &Homes,
) -> Value {
    let graphs: Vec<Option<&str>> = homes
        .iter()
        .map(|g| g.as_ref().map(NamedNode::as_str))
        .collect();
    let mut answer = json!({ "shape": shape.as_str(), "graphs": graphs });
    let read_only = |mut answer: Value, reason: String| {
        answer["editable"] = json!(false);
        answer["reason"] = json!(reason);
        answer
    };
    let (Some(graph), 1) = (homes.first(), homes.len()) else {
        return read_only(answer, several(shape));
    };
    let graph = graph.as_ref();
    let held = match entry
        .engine
        .data_shape_in(shape, graph, view.graphs.as_ref())
    {
        Ok(held) => held,
        Err(e) => return read_only(answer, e.to_string()),
    };
    let reason = refused.map(str::to_owned).or_else(|| {
        let g = graph_ref(graph);
        if !rights.adds(g) {
            Some(format!("You may not write {}", graph_text(graph)))
        } else if !rights.removes(g) {
            Some(format!("You may only add to {}", graph_text(graph)))
        } else {
            None
        }
    });
    answer["editable"] = json!(reason.is_none());
    if let Some(reason) = reason {
        answer["reason"] = json!(reason);
    }
    // The property shapes that other shapes share, by path: they are not changed from here.
    let mut shared: Vec<Value> = held
        .triples
        .objects_for_subject_predicate(shape, &edit::sh("property"))
        .filter_map(edit::node_of)
        .filter_map(|p| {
            let by = held.shared.get(&p)?;
            match held
                .triples
                .object_for_subject_predicate(&p, &edit::sh("path"))
            {
                Some(TermRef::NamedNode(path)) => {
                    Some(json!({ "path": path.as_str(), "with": by }))
                }
                _ => None,
            }
        })
        .collect();
    shared.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    answer["shared"] = json!(shared);
    answer["etag"] = json!(tag(&held));
    answer
}

/// `PATCH`: the body's changes made in the shape's graph. `quota` is asked when they add.
#[allow(clippy::too_many_arguments)]
pub(crate) fn change(
    state: &State,
    entry: &Entry,
    params: &Params,
    view: &View,
    rights: &Rights<'_>,
    if_match: Option<&str>,
    body: &str,
    quota: &dyn Fn() -> Result<(), HttpError>,
) -> Result<Reply, HttpError> {
    let shape =
        asked(params)?.ok_or_else(|| HttpError::bad_request("Give the node shape: shape=<iri>"))?;
    let homes = homes_of(entry, view, &shape)?;
    let (Some(graph), 1) = (homes.first(), homes.len()) else {
        return Err(HttpError(409, several(&shape)));
    };
    let graph = graph.as_ref();
    let g = graph_ref(graph);
    if !rights.adds(g) {
        return Err(HttpError(
            403,
            format!("You may not write {}", graph_text(graph)),
        ));
    }
    let body: Value = serde_json::from_str(body)
        .map_err(|e| HttpError::bad_request(format!("Invalid JSON: {e}")))?;
    let readable = view.graphs.as_ref();
    let held = entry.engine.data_shape_in(&shape, graph, readable)?;
    let changed_since = || {
        HttpError(
            412,
            format!("The shape {shape} changed since it was read: read it again"),
        )
    };
    if let Some(wanted) = if_match {
        let now = tag(&held);
        if !wanted
            .split(',')
            .map(str::trim)
            .any(|w| w == "*" || w.strip_prefix("W/").unwrap_or(w) == now)
        {
            return Err(changed_since());
        }
    }
    let after =
        edit::changed(state, entry, view, &shape, &held.triples, &body).map_err(|e| match e.0 {
            404 => HttpError(
                409,
                format!(
                    "{} in {}: change it in the dataset's own set",
                    e.1,
                    graph_text(graph)
                ),
            ),
            _ => e,
        })?;
    let (removed, added) = difference(&held, &after)?;
    if removed.is_empty() && added.is_empty() {
        return Ok(reply(
            &json!({ "shape": shape.as_str(), "graph": graph.map(NamedNode::as_str), "removed": 0, "added": 0 }),
            Some(tag(&held)),
        ));
    }
    if !removed.is_empty() && !rights.removes(g) {
        return Err(HttpError(
            403,
            format!(
                "The change removes or replaces values in {}, to which you may only add",
                graph_text(graph)
            ),
        ));
    }
    checked(&held.triples, &after)?;
    if !added.is_empty() {
        quota()?;
    }
    if !entry
        .engine
        .change_data_shape(&shape, &held, readable, &removed, &added)?
    {
        return Err(changed_since());
    }
    // No ETag: another write may have followed, and its shape was not read here.
    Ok(reply(
        &json!({
            "shape": shape.as_str(),
            "graph": graph.map(NamedNode::as_str),
            "removed": removed.len(),
            "added": added.len(),
        }),
        None,
    ))
}

/// What the change takes away and adds. Triples that another shape reaches too stay; a change
/// of a property shape that others share is refused, as it would change them as well.
fn difference(held: &DataShape, after: &Graph) -> Result<(Vec<Triple>, Vec<Triple>), HttpError> {
    let sharers = |n: &NamedOrBlankNode| held.shared.get(n);
    let refuse = |by: &BTreeSet<String>| {
        HttpError(
            409,
            format!(
                "Other shapes share this property shape ({}): changing it here would change \
                 them too. Change it by writing the data, or in the dataset's own set",
                by.iter().cloned().collect::<Vec<_>>().join(", ")
            ),
        )
    };
    let is_property = |n: &NamedOrBlankNode| {
        held.triples
            .triples_for_subject(n)
            .any(|t| t.predicate == edit::sh("path").as_ref())
    };
    let mut removed = Vec::new();
    for t in &held.triples {
        if after.contains(t) {
            continue;
        }
        let t = t.into_owned();
        match sharers(&t.subject) {
            Some(by) if is_property(&t.subject) => return Err(refuse(by)),
            Some(_) => {}
            None => removed.push(t),
        }
    }
    let mut added = Vec::new();
    for t in after {
        if held.triples.contains(t) {
            continue;
        }
        let t = t.into_owned();
        if let Some(by) = sharers(&t.subject) {
            return Err(refuse(by));
        }
        added.push(t);
    }
    Ok((removed, added))
}

/// Refuses a change that breaks the shape: what a set's check finds in it after and not before.
fn checked(before: &Graph, after: &Graph) -> Result<(), HttpError> {
    let now = shapes::check(after);
    if now.is_empty() {
        return Ok(());
    }
    let old = shapes::check(before);
    let new: Vec<String> = now.into_iter().filter(|e| !old.contains(e)).collect();
    if new.is_empty() {
        Ok(())
    } else {
        Err(super::invalid(&new))
    }
}
