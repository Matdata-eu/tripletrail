//! `GET /{ds}/search/graphs?class=` (#2417): the graphs a new record of a class can go to, and
//! the one that the Records page proposes.

use super::{lookup_class, sets_for};
use crate::admin::Entry;
use crate::{HttpError, Params, Reply, State, View};
use serde_json::json;
use tripletrail::ReadableGraphs;
use tripletrail::oxigraph::model::vocab::rdf;
use tripletrail::oxigraph::model::{GraphNameRef, NamedNode, NamedOrBlankNode};
use tripletrail::shapes::Reader;

/// The most named graphs looked at and listed.
const MAX_GRAPHS: usize = 1000;

/// The default graph's name here, as `/$/access/explain` and the Graph Store Protocol write it.
const DEFAULT: &str = "default";

/// Answers `{"graphs": [...], "proposed": …}`: the graphs that the caller may add to, `default`
/// first, and the one for a new record of `class`. That is the graph that holds all records of
/// the class the caller sees; else the default graph; else the one graph the caller may add to.
/// It is left out when none of these can be added to. `graphs` is empty when there is nothing to
/// choose or to say: a default graph that is not the union of all graphs, which the REST API
/// only writes to, or a dataset without named graphs. `granted`: the graphs the caller may add
/// to, when not all; `writable`: whether it may write at all.
pub(crate) fn graphs(
    state: &State,
    entry: &Entry,
    params: &Params,
    view: &View,
    granted: Option<&ReadableGraphs>,
    writable: bool,
) -> Result<Reply, HttpError> {
    let class = params
        .get("class")
        .ok_or_else(|| HttpError::bad_request("Missing the class parameter"))?;
    let sets = sets_for(state, entry, view, Reader::Search)?;
    let set = lookup_class(&sets, class)
        .ok_or_else(|| HttpError(404, format!("No class {class} to write to")))?;
    let answer = |body: serde_json::Value| {
        Ok(Reply::bytes(
            200,
            "application/json",
            body.to_string().into_bytes(),
        ))
    };
    if !writable || !entry.engine.union_default_graph() {
        return answer(json!({ "graphs": [] }));
    }
    let store = entry.engine.store();
    // The graph of the kept entailment is made from the data and never written.
    let inferred = entry.engine.rdfs_entailment();
    let readable = |g: GraphNameRef<'_>| view.graphs.as_ref().is_none_or(|r| r.contains(g));
    let may = |g: GraphNameRef<'_>| granted.is_none_or(|w| w.contains(g));
    let seen: Vec<NamedNode> = store
        .named_graphs()?
        .into_iter()
        .filter_map(|g| match g {
            NamedOrBlankNode::NamedNode(g) => Some(g),
            NamedOrBlankNode::BlankNode(_) => None,
        })
        .filter(|g| inferred.as_ref() != Some(g) && readable(g.as_ref().into()))
        .take(MAX_GRAPHS)
        .collect();
    let mut named: Vec<&NamedNode> = seen.iter().filter(|g| may((*g).as_ref().into())).collect();
    // A graph that the caller may add to and that has no triples yet, or that it can't read.
    named.extend(granted.iter().flat_map(|w| &w.named));
    named.retain(|g| inferred.as_ref() != Some(*g));
    named.sort_by_key(|g| g.as_str());
    named.dedup();
    let default = may(GraphNameRef::DefaultGraph);
    if named.is_empty() {
        return answer(json!({ "graphs": [] }));
    }
    // Where the class's records are: a look at the index per graph, until a second one.
    let mut homes = Vec::new();
    let all = std::iter::once(GraphNameRef::DefaultGraph)
        .filter(|g| readable(*g))
        .chain(seen.iter().map(|g| g.as_ref().into()));
    for g in all {
        let mut records = store.quads_for_pattern(
            None,
            Some(rdf::TYPE),
            Some(set.class.as_ref().into()),
            Some(g),
        );
        if records.next().transpose()?.is_some() {
            homes.push(g);
            if homes.len() == 2 {
                break;
            }
        }
    }
    let name = |g: GraphNameRef<'_>| match g {
        GraphNameRef::NamedNode(n) => n.as_str().to_owned(),
        _ => DEFAULT.to_owned(),
    };
    let proposed = match homes[..] {
        [one] if may(one) => Some(name(one)),
        _ if default => Some(DEFAULT.to_owned()),
        _ => match named[..] {
            [one] => Some(one.as_str().to_owned()),
            _ => None,
        },
    };
    let graphs: Vec<&str> = default
        .then_some(DEFAULT)
        .into_iter()
        .chain(named.iter().map(|g| g.as_str()))
        .collect();
    let mut out = json!({ "graphs": graphs });
    if let Some(g) = proposed {
        out["proposed"] = g.into();
    }
    answer(out)
}
