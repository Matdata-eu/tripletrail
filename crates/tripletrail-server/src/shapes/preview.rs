//! What validation would say with unsaved shape changes (#1165): `POST
//! /$/datasets/{name}/shapes/edit?dry=true&validate=true` validates the dataset's data with
//! the validation reader's shapes as they are and as the edit would make them, in one read
//! of the store, and answers the results that are new and gone, by shape. Nothing is saved.
//! The enterprise shape proposals (#145) compare the same way.

use crate::admin::Entry;
use crate::{Context, HttpError, Params, Reply, State, View};
use serde_json::{Map, Value, json};
use std::sync::Mutex;
use std::time::Duration;
use tripletrail::oxigraph::model::vocab::rdf;
use tripletrail::oxigraph::model::{Graph, GraphName, NamedNode, NamedOrBlankNodeRef, TermRef};
use tripletrail::shapes::{Reader, SetFile};

/// New results a validation lists, at most.
pub(crate) const NEW_LISTED: usize = 20;
/// Distinct results a validation tells apart, at most: past it, it gives counts by shape and
/// not which results are new or gone.
const RESULTS_COMPARED: usize = tripletrail::shacl::FINDING_KEYS_HELD;
/// Results of the shapes as they are that a comparison keeps in full, to list the first gone
/// ones: the rest are counted only.
const GONE_HELD: usize = 10_000;

/// The datasets (by shapes folder) with a preview running: one at a time on each, as each
/// reads all of the data it validates, twice.
static PREVIEWING: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

/// A dataset's turn to preview, given back when dropped.
struct Turn(std::path::PathBuf);

impl Turn {
    fn take(folder: &std::path::Path) -> Result<Self, HttpError> {
        let mut running = PREVIEWING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if running.iter().any(|f| f == folder) {
            return Err(HttpError(
                503,
                "Another preview of validation is running on this dataset: try again when it is done"
                    .to_owned(),
            ));
        }
        running.push(folder.to_owned());
        Ok(Self(folder.to_owned()))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut running = PREVIEWING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        running.retain(|f| *f != self.0);
    }
}

/// A term as text: an IRI as it is, anything else as in N-Triples.
fn text_of(t: &tripletrail::oxigraph::model::Term) -> String {
    match t {
        tripletrail::oxigraph::model::Term::NamedNode(n) => n.as_str().to_owned(),
        other => other.to_string(),
    }
}

/// A SHACL path as text, in SPARQL's syntax.
fn path_text(p: &tripletrail::shacl::Path) -> String {
    use tripletrail::shacl::Path;
    let inner = |p: &Path| match p {
        Path::Predicate(_) => path_text(p),
        _ => format!("({})", path_text(p)),
    };
    match p {
        Path::Predicate(n) => n.as_str().to_owned(),
        Path::Inverse(p) => format!("^{}", inner(p)),
        Path::Sequence(list) => list.iter().map(inner).collect::<Vec<_>>().join("/"),
        Path::Alternative(list) => list.iter().map(inner).collect::<Vec<_>>().join("|"),
        Path::ZeroOrMore(p) => format!("{}*", inner(p)),
        Path::OneOrMore(p) => format!("{}+", inner(p)),
        Path::ZeroOrOne(p) => format!("{}?", inner(p)),
    }
}

/// One result in full: its focus node, shape, component, severity, path and value.
fn result_json(r: &tripletrail::shacl::ValidationResult<'_>, shape: &str) -> Value {
    let mut one = json!({
        "focus": text_of(&r.focus_node),
        "shape": shape,
        "component": text_of(&r.source_constraint_component),
        "severity": text_of(r.severity),
    });
    if let Some(path) = r.result_path.as_deref() {
        one["path"] = json!(path_text(path));
    }
    if let Some(value) = &r.value {
        one["value"] = json!(text_of(value));
    }
    one
}

/// [`compare`] on the default graph, as a proposal validates.
#[cfg_attr(not(all(feature = "enterprise", feature = "git")), allow(dead_code))]
pub(crate) fn validation(
    engine: &tripletrail::Engine,
    before: &Graph,
    after: &Graph,
    timeout: Option<Duration>,
) -> Value {
    compare(engine, before, after, timeout, &[], None)
}

/// The bytes a quad of a copied union of graphs is counted at: its ids in the copy's
/// permutations and the sort that makes them (#1165).
pub(crate) const COPIED_QUAD_BYTES: usize = 200;

/// The data validated with `before` and with `after` (the validation reader's shapes as they
/// are and as changed), both in one read of the store so that they see the same data: the
/// default graph, or the union of `graphs`, copied with at most `max_quads` quads (else
/// `failed`, before anything is copied). Results are told apart by their finding key
/// (focus node, path, value, shape, component and severity: `ValidationResult::key`), and
/// folded as they come: a count per result and per shape, the first [`NEW_LISTED`] new ones
/// in full, and the results of `before` up to [`GONE_HELD`] to list the first gone ones.
/// Gives how many results each set gives, how many are new and gone, both by shape, and the
/// first of each; past [`RESULTS_COMPARED`] distinct results, the counts by shape only
/// (`compared: false`).
pub(crate) fn compare(
    engine: &tripletrail::Engine,
    before: &Graph,
    after: &Graph,
    timeout: Option<Duration>,
    graphs: &[GraphName],
    max_quads: Option<usize>,
) -> Value {
    use std::collections::HashMap;
    let started = std::time::Instant::now();
    let (engine, _deadline) = crate::with_deadline(engine, timeout);
    // Per result: after's count less before's, and its shape (an index into `shapes`).
    let mut found: HashMap<u128, (i64, u32)> = HashMap::new();
    let mut shapes: Vec<String> = Vec::new();
    let mut shape_index: HashMap<String, u32> = HashMap::new();
    let mut by_shape: Vec<[u64; 3]> = Vec::new(); // before, after, new
    let (mut counts, mut new, mut compared) = ([0u64; 2], 0u64, true);
    let mut listed: Vec<Value> = Vec::new();
    // Before's results in full, by key, to list the gone ones.
    let mut held: HashMap<u128, Value> = HashMap::new();
    // A blank node shape is told by what it says (in its set), not by its label.
    let sets = [before, after];
    let mut blank: HashMap<(usize, tripletrail::oxigraph::model::Term), String> = HashMap::new();
    let data: Vec<tripletrail::oxigraph::model::GraphNameRef<'_>> =
        graphs.iter().map(GraphName::as_ref).collect();
    let outcome =
        engine.validate_graphs_results_in(&data, &[before, after], max_quads, &mut |set, r| {
            counts[set] += 1;
            let shape = match r.source_shape {
                tripletrail::oxigraph::model::Term::BlankNode(_) => blank
                    .entry((set, r.source_shape.clone()))
                    .or_insert_with(|| inline(sets[set], r.source_shape.as_ref()))
                    .clone(),
                other => text_of(other),
            };
            let index = match shape_index.get(&shape) {
                Some(i) => *i,
                None => {
                    let i = shapes.len() as u32;
                    shapes.push(shape.clone());
                    shape_index.insert(shape, i);
                    by_shape.push([0; 3]);
                    i
                }
            };
            by_shape[index as usize][set] += 1;
            if !compared {
                return;
            }
            let key = r.key();
            if found.len() >= RESULTS_COMPARED && !found.contains_key(&key) {
                compared = false;
                found = HashMap::new();
                held = HashMap::new();
                return;
            }
            let entry = found.entry(key).or_insert((0, index));
            if set == 0 {
                entry.0 -= 1;
                if held.len() < GONE_HELD {
                    held.entry(key)
                        .or_insert_with(|| result_json(&r, &shapes[index as usize]));
                }
            } else {
                entry.0 += 1;
                // Before is done: an occurrence past before's count of it is new.
                if entry.0 > 0 {
                    new += 1;
                    by_shape[index as usize][2] += 1;
                    if listed.len() < NEW_LISTED {
                        listed.push(result_json(&r, &shapes[index as usize]));
                    }
                }
            }
        });
    let ms = started.elapsed().as_millis() as u64;
    if let Err(e) = outcome {
        return json!({ "status": "failed", "error": e.to_string(), "ms": ms });
    }
    let mut answer = json!({
        "status": "done",
        "before": counts[0],
        "after": counts[1],
        "compared": compared,
        "ms": ms,
    });
    if compared {
        let mut gone_by = vec![0u64; shapes.len()];
        let mut gone_listed: Vec<Value> = Vec::new();
        let mut gone = 0u64;
        for (key, (k, index)) in &found {
            if *k < 0 {
                gone += (-k) as u64;
                gone_by[*index as usize] += (-k) as u64;
                if let Some(one) = held.get(key) {
                    gone_listed.push(one.clone());
                }
            }
        }
        // In a fixed order, whatever the hash map's: by shape, focus node and the rest.
        gone_listed.sort_by_key(|v| v.to_string());
        gone_listed.truncate(NEW_LISTED);
        let by = |counts: &dyn Fn(usize) -> u64| {
            let mut order: Vec<usize> = (0..shapes.len()).filter(|i| counts(*i) > 0).collect();
            order.sort_by(|a, b| {
                counts(*b)
                    .cmp(&counts(*a))
                    .then(shapes[*a].cmp(&shapes[*b]))
            });
            json!(
                order
                    .iter()
                    .take(NEW_LISTED)
                    .map(|i| json!({ "shape": shapes[*i], "results": counts(*i) }))
                    .collect::<Vec<_>>()
            )
        };
        answer["new"] = json!(new);
        answer["gone"] = json!(gone);
        answer["newByShape"] = by(&|i| by_shape[i][2]);
        answer["goneByShape"] = by(&|i| gone_by[i]);
        answer["newResults"] = json!(listed);
        answer["goneResults"] = json!(gone_listed);
    } else {
        // Too many to tell apart: the shapes with more results than before.
        let mut order: Vec<usize> = (0..shapes.len()).collect();
        let more = |i: &usize| by_shape[*i][1].saturating_sub(by_shape[*i][0]);
        order.retain(|i| more(i) > 0);
        order.sort_by(|a, b| more(b).cmp(&more(a)).then(shapes[*a].cmp(&shapes[*b])));
        answer["moreByShape"] = json!(order.iter().take(NEW_LISTED)
            .map(|i| json!({ "shape": shapes[*i], "before": by_shape[*i][0], "after": by_shape[*i][1] }))
            .collect::<Vec<_>>());
    }
    answer
}

/// The target predicates of SHACL Core: a node shape without them (and without an implicit
/// class target) is checked only where another shape points to it.
const TARGETS: [&str; 5] = [
    "targetClass",
    "targetNode",
    "targetSubjectsOf",
    "targetObjectsOf",
    "target",
];

/// `shapes` with the targets of every node shape but `keep` taken away (`shape=`): the run
/// checks that shape's focus nodes only, and the shapes it uses where it uses them.
fn only(shapes: &Graph, keep: &NamedNode) -> Graph {
    let sh = |l: &str| NamedNode::new_unchecked(format!("http://www.w3.org/ns/shacl#{l}"));
    let classes = [
        "http://www.w3.org/2000/01/rdf-schema#Class",
        "http://www.w3.org/2002/07/owl#Class",
    ];
    let mut out = Graph::new();
    for t in shapes {
        let other = t.subject != NamedOrBlankNodeRef::from(keep.as_ref());
        let target = TARGETS.iter().any(|p| t.predicate == sh(p).as_ref());
        let implicit = t.predicate == rdf::TYPE
            && matches!(t.object, TermRef::NamedNode(c) if classes.contains(&c.as_str()));
        if other && (target || implicit) {
            continue;
        }
        out.insert(t);
    }
    out
}

/// `POST …/shapes/edit?dry=true&validate=true`: the dry edit of the body, and what
/// validation says with it (`validation`, as [`compare`] gives it). `shape=` validates one
/// node shape; `graph=` (repeatable; `default` for the default graph) and `inferred=true` (the
/// graph that holds the dataset's kept entailment) choose the data. Within the dataset's
/// query time limit (`timeout=` asks for less), as a read of the dataset; the caller is one of
/// its admins, who read all of it.
pub(crate) fn edit_and_validate(
    state: &State,
    entry: &std::sync::Arc<Entry>,
    folder: &std::path::Path,
    request: &mut tiny_http::Request,
    params: &Params,
    context: &mut Context,
) -> Result<Reply, HttpError> {
    let body = crate::read_body(request, state.options.max_body)?;
    let value: Value = serde_json::from_str(&body)
        .map_err(|e| HttpError::bad_request(format!("Invalid JSON: {e}")))?;
    // No change at all (#1166): the shapes as they are, validated once. Their results all
    // come as new ones, against an empty set, and the answer says `current: true`.
    let none = |k: &str| value[k].as_array().is_none_or(Vec::is_empty);
    // The set's own settings (#1168) are a change too.
    let current = none("changes")
        && none("profiles")
        && none("groups")
        && value["set"].as_object().is_none_or(Map::is_empty);
    let view = View::default();
    let (mut before, mut after, changed) = if current {
        let now = super::projected(state, entry, Reader::Validation, &view)?;
        (Graph::new(), now, json!([]))
    } else {
        // The whole set as the edit makes it, written nowhere.
        let mut dry = Params(
            params
                .0
                .iter()
                .filter(|(k, _)| k != "dry" && k != "all")
                .cloned()
                .collect(),
        );
        dry.0.push(("dry".to_owned(), "true".to_owned()));
        dry.0.push(("all".to_owned(), "true".to_owned()));
        let edited = super::edit::edit(state, entry, folder, &dry, &value, None)?;
        let files: Vec<SetFile> = edited["files"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, text)| SetFile {
                name: name.clone(),
                text: text.as_str().unwrap_or_default().to_owned(),
            })
            .collect();
        (
            super::projected(state, entry, Reader::Validation, &view)?,
            super::projected_with(state, entry, Reader::Validation, &view, &files)?,
            edited["changed"].clone(),
        )
    };
    if let Some(shape) = params.get("shape") {
        let shape =
            NamedNode::new(shape).map_err(|e| HttpError::bad_request(format!("shape: {e}")))?;
        if before.triples_for_subject(&shape).next().is_none()
            && after.triples_for_subject(&shape).next().is_none()
        {
            return Err(HttpError(404, format!("No node shape {shape}")));
        }
        before = only(&before, &shape);
        after = only(&after, &shape);
    }
    let mut graphs: Vec<GraphName> = Vec::new();
    for g in params.all("graph") {
        let g = match g {
            "default" => GraphName::DefaultGraph,
            g => {
                let n =
                    NamedNode::new(g).map_err(|e| HttpError::bad_request(format!("graph: {e}")))?;
                if !entry.engine.store().contains_named_graph(n.as_ref())? {
                    return Err(HttpError(404, format!("No graph {n}")));
                }
                GraphName::NamedNode(n)
            }
        };
        if !graphs.contains(&g) {
            graphs.push(g);
        }
    }
    match params.get("inferred") {
        None | Some("false" | "0") => {}
        Some("" | "true" | "1") => {
            let Some((into, _)) = entry.engine.kept_entailment() else {
                return Err(HttpError::bad_request(
                    "inferred=true validates the entailment the dataset keeps, and it keeps none: see POST /$/datasets/{name}/entailment",
                ));
            };
            if graphs.is_empty() {
                graphs.push(GraphName::DefaultGraph);
            }
            let into = GraphName::NamedNode(into);
            if !graphs.contains(&into) {
                graphs.push(into);
            }
        }
        Some(other) => {
            return Err(HttpError::bad_request(format!(
                "inferred is true or false, not {other:?}"
            )));
        }
    }
    let asked = params
        .get("timeout")
        .map(crate::parse_timeout)
        .transpose()?;
    // A read of the dataset: it takes a turn under the dataset's limits, like a query.
    crate::use_dataset(state, context, entry)?;
    let timeout = context.limits.timeout(asked);
    let _turn = Turn::take(folder)?;
    // A union of graphs is copied within the budget the facet indexes have: a quarter of the
    // dataset's maxMemory or of the server's --memory-limit, the lower.
    let max_quads =
        crate::facet_index::budget(crate::limits::Limits::of(state, &entry.name).max_memory)
            .map(|bytes| bytes / COPIED_QUAD_BYTES);
    let validation = compare(&entry.engine, &before, &after, timeout, &graphs, max_quads);
    Ok(crate::json_reply(
        200,
        &json!({ "changed": changed, "current": current, "validation": validation }),
    ))
}

/// A term as text, a blank node written out with its triples (sorted), within `g`.
/// A blank node already on the path is written `[ … ]`, and one term writes at most
/// [`INLINE_STEPS`] blank nodes, so blank nodes that point at each other take bounded work.
pub(crate) fn inline(g: &Graph, t: TermRef<'_>) -> String {
    let mut path = Vec::new();
    let mut steps = INLINE_STEPS;
    inline_within(g, t, &mut path, &mut steps)
}

/// Blank nodes one written term goes through, at most.
const INLINE_STEPS: usize = 2_000;

fn inline_within(
    g: &Graph,
    t: TermRef<'_>,
    path: &mut Vec<tripletrail::oxigraph::model::BlankNode>,
    steps: &mut usize,
) -> String {
    match t {
        TermRef::BlankNode(b) => {
            if *steps == 0 || path.iter().any(|p| p.as_ref() == b) {
                return "[ … ]".to_owned();
            }
            *steps -= 1;
            path.push(b.into_owned());
            let mut parts: Vec<String> = g
                .triples_for_subject(b)
                .map(|t| {
                    format!(
                        "{} {}",
                        t.predicate,
                        inline_within(g, t.object, path, steps)
                    )
                })
                .collect();
            path.pop();
            parts.sort();
            format!("[ {} ]", parts.join(" ; "))
        }
        other => other.to_string(),
    }
}
