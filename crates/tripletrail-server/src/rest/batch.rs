//! `POST /{ds}/api/batch` (#1152): many records created, replaced, changed and deleted in one
//! transaction, each operation as its own `POST`, `PUT`, `PATCH` or `DELETE` on
//! `/{ds}/api/v1/…` would be (see [`super::write`]), with an answer per operation.
//!
//! ```json
//! { "operations": [
//!   { "method": "POST", "dataset": "station", "record": { "name": "Halle" } },
//!   { "method": "PATCH", "dataset": "station", "id": "https://…#BXC", "record": { "name": "…" }, "ifMatch": "\"…\"" },
//!   { "method": "DELETE", "dataset": "section", "id": "https://…#S01" } ] }
//! ```
//!
//! All or nothing: every operation is checked against the data as it is before the batch, and
//! when one cannot be written (the status its own request would answer: 404, 409, 412, 422,
//! 403…) nothing is written, the answer has that status, and the other operations say `424`.
//! A record is written by one operation at most. Records that break their shapes are written
//! and flagged, as by the single writes; a dataset set to refuse them answers `422`, with the
//! violations at the operation that adds each. `dry=true` checks the whole batch and writes nothing.

use super::kept::{carry, record_sets};
use super::refused::told;
use super::write::{
    GeometryEdit, Method, Op, Plan, Refused, commit, may_write_plan, plan, referenced_by,
    violations, would_refuse, writer,
};
use super::{find, records};
use crate::View;
use crate::admin::Entry;
use crate::{HttpError, Params, Reply, State};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::time::Duration;
use tripletrail::oxigraph::model::{NamedNode, Term};

/// The most operations one batch takes.
pub(crate) const MAX_OPERATIONS: usize = 1_000;

/// An operation's outcome: its result, or why it cannot be written.
type Outcome = Result<(Plan, usize), Value>;

/// Answers a batch (see the module documentation). `quota` refuses a batch that adds data
/// while the dataset is over a quota; a batch of deletes only does not ask it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn batch(
    state: &State,
    entry: &Entry,
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
    body: &[u8],
    options: &tripletrail::UpdateOptions,
    quota: &dyn Fn() -> Result<(), HttpError>,
) -> Result<Reply, HttpError> {
    batch_with(
        state,
        entry,
        params,
        timeout,
        view,
        body,
        options,
        quota,
        &[],
    )
}

/// [`batch`], with the geometry each operation writes besides its record (`geometries` by the
/// operations' places, shorter when the last ones write none): the CSV import's (#1496).
#[allow(clippy::too_many_arguments)]
pub(crate) fn batch_with(
    state: &State,
    entry: &Entry,
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
    body: &[u8],
    options: &tripletrail::UpdateOptions,
    quota: &dyn Fn() -> Result<(), HttpError>,
    geometries: &[Option<GeometryEdit>],
) -> Result<Reply, HttpError> {
    if let Some((name, _)) = params
        .0
        .iter()
        .find(|(n, _)| !matches!(n.as_str(), "dry" | "timeout"))
    {
        return Err(HttpError::bad_request(format!(
            "Unknown parameter {name}: this resource takes dry, timeout"
        )));
    }
    let dry = match params.get("dry") {
        None | Some("false") => false,
        Some("true") => true,
        Some(other) => {
            return Err(HttpError::bad_request(format!(
                "dry is true or false, not {other}"
            )));
        }
    };
    let operations = match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(mut map)) => match map.remove("operations") {
            Some(Value::Array(ops)) => ops,
            _ => {
                return Err(HttpError::bad_request(
                    "The body must be {\"operations\": [...]}",
                ));
            }
        },
        Ok(_) => {
            return Err(HttpError::bad_request(
                "The body must be {\"operations\": [...]}",
            ));
        }
        Err(e) => return Err(HttpError::bad_request(format!("Unreadable JSON: {e}"))),
    };
    if operations.is_empty() {
        return Err(HttpError::bad_request("The batch has no operations"));
    }
    if operations.len() > MAX_OPERATIONS {
        return Err(HttpError(
            413,
            format!(
                "The batch has {} operations: at most {MAX_OPERATIONS}, send it in parts",
                operations.len()
            ),
        ));
    }
    if view.rows.is_some() {
        return Err(HttpError(
            403,
            "Row-level rules limit what you see of this dataset: write it with SPARQL updates"
                .to_owned(),
        ));
    }
    // The batch is one step among the REST writes to the dataset, from reading to writing.
    let lock = writer(entry.id);
    let writing = lock.lock().unwrap_or_else(|e| e.into_inner());
    let (sets, version) = record_sets(state, entry, view)?;
    let ops: Vec<Result<Op<'_>, Value>> = operations
        .iter()
        .enumerate()
        .map(|(i, o)| read_op(i, o, &sets))
        .collect();
    if ops
        .iter()
        .any(|o| o.as_ref().is_ok_and(|o| o.method != Method::Delete))
    {
        quota()?;
    }
    let mut seen: HashMap<NamedNode, usize> = HashMap::new();
    let mut outcomes: Vec<Outcome> = Vec::with_capacity(ops.len());
    for (i, op) in ops.iter().enumerate() {
        let op = match op {
            Ok(op) => op,
            Err(failure) => {
                outcomes.push(Err(failure.clone()));
                continue;
            }
        };
        let planned = plan(
            state,
            entry,
            &sets,
            op,
            None,
            geometries.get(i).and_then(Option::as_ref),
            options,
            false,
            timeout,
            view,
        )
        .and_then(|p| {
            may_write_plan(&p, options)?;
            Ok(p)
        });
        outcomes.push(match planned {
            Ok(p) => match seen.get(&p.named) {
                Some(first) => Err(failed(
                    i,
                    409,
                    format!(
                        "Operation {first} writes {} too: a batch writes a record once",
                        p.named
                    ),
                    Vec::new(),
                )),
                None => {
                    seen.insert(p.named.clone(), i);
                    Ok((p, i))
                }
            },
            Err(Refused::Problem(status, title, errors)) => Err(failed(i, status, title, errors)),
            Err(Refused::Http(HttpError(status, message))) => {
                Err(failed(i, status, message, Vec::new()))
            }
        });
    }
    // Any failure: nothing is written.
    if let Some(first) = outcomes.iter().position(Result::is_err) {
        drop(writing);
        let status = outcomes[first]
            .as_ref()
            .err()
            .and_then(|f| f["status"].as_u64())
            .and_then(|s| u16::try_from(s).ok())
            .unwrap_or(400);
        let results: Vec<Value> = outcomes
            .into_iter()
            .enumerate()
            .map(|(i, o)| match o {
                Err(f) => f,
                Ok(_) => json!({
                    "index": i,
                    "status": 424,
                    "message": format!("Not written: operation {first} cannot be"),
                }),
            })
            .collect();
        let answer = json!({
            "written": false,
            "detail": format!("Operation {first} cannot be written, so nothing was"),
            "results": results,
        });
        return Ok(Reply::bytes(
            status,
            "application/json",
            answer.to_string().into_bytes(),
        ));
    }
    let mut plans: Vec<(Plan, usize)> = outcomes.into_iter().filter_map(Result::ok).collect();
    let method = |i: usize| ops[i].as_ref().map(|o| o.method).ok();
    // The shape results of each record written, against the data as the whole batch leaves
    // it: records of one batch may refer to each other.
    {
        let mut removed = Vec::new();
        let mut added = Vec::new();
        for (p, _) in &plans {
            removed.extend(p.removed());
            added.extend(p.added().iter().cloned());
        }
        let focus: Vec<(usize, Term)> = plans
            .iter()
            .enumerate()
            .filter(|(_, (_, i))| method(*i) != Some(Method::Delete))
            .map(|(k, (p, _))| (k, Term::from(p.named.clone())))
            .collect();
        let records: Vec<(&super::ApiSet, &Term)> = focus
            .iter()
            .filter_map(|(k, t)| Some((ops[plans[*k].1].as_ref().ok()?.set, t)))
            .collect();
        let found = violations(state, entry, view, &removed, &added, &records, timeout)?;
        for ((k, _), v) in focus.iter().zip(found) {
            plans[*k].0.violations = v;
        }
    }
    let writes: Vec<(&super::ApiSet, &Plan)> = plans
        .iter()
        .filter_map(|(p, i)| Some((ops[*i].as_ref().ok()?.set, p)))
        .collect();
    if dry {
        let refusal = would_refuse(entry, &writes, timeout, view)?;
        drop(writing);
        let mut results = Vec::with_capacity(plans.len());
        for (p, i) in &plans {
            let mut r = json!({
                "index": i,
                "status": status(method(*i), p.exists),
                "id": p.named.as_str(),
                "created": !p.exists,
                "violations": p.violations,
            });
            if method(*i) == Some(Method::Delete) {
                r["referencedBy"] = referenced_by(entry, &p.named, timeout, view)?.into();
                if let Some(stays) = &p.stays {
                    r["stays"] = stays.clone();
                }
            }
            let errors = refusal.as_ref().map(|r| r.of(Some(*i))).unwrap_or_default();
            if !errors.is_empty() {
                told(&mut r, errors);
            }
            results.push(r);
        }
        let mut answer = json!({ "dry": true, "written": false, "results": results });
        if let Some(refusal) = refusal {
            told(&mut answer, refusal.of(None));
        }
        return Ok(Reply::bytes(
            200,
            "application/json",
            answer.to_string().into_bytes(),
        ));
    }
    let refusal = commit(entry, &writes, options, timeout, view)?;
    if refusal.is_none() {
        let of_sets: Vec<(&super::ApiSet, &Plan)> = plans
            .iter()
            .filter_map(|(p, i)| Some((ops[*i].as_ref().ok()?.set, p)))
            .collect();
        carry(state, entry, view, &sets, version, &of_sets);
    }
    drop(writing);
    if let Some(refusal) = refusal {
        let results: Vec<Value> = (0..plans.len())
            .map(|i| match refusal.of(Some(i)) {
                errors if errors.is_empty() => failed(
                    i,
                    424,
                    "Not written: the batch is refused".to_owned(),
                    errors,
                ),
                errors => failed(
                    i,
                    422,
                    "It breaks the shapes of the dataset".to_owned(),
                    errors,
                ),
            })
            .collect();
        let mut answer = json!({
            "written": false,
            "detail": refusal.detail(),
            "resultCount": refusal.count(),
            "results": results,
        });
        told(&mut answer, refusal.of(None));
        return Ok(Reply::bytes(
            422,
            "application/json",
            answer.to_string().into_bytes(),
        ));
    }
    // The records as they are now, under the new data's shapes, read per dataset.
    let (sets, _) = record_sets(state, entry, view)?;
    let mut read: HashMap<String, (String, Value)> = HashMap::new();
    let mut by_set: HashMap<&str, Vec<NamedNode>> = HashMap::new();
    for (p, i) in &plans {
        if method(*i) != Some(Method::Delete)
            && let Ok(op) = &ops[*i]
        {
            by_set
                .entry(op.set.slug.as_str())
                .or_default()
                .push(p.named.clone());
        }
    }
    for (slug, iris) in by_set {
        let set = find(&sets, slug)?;
        for record in records(entry, &sets, set, &iris, None, timeout, view)? {
            if let Some(id) = record.get("id").and_then(Value::as_str) {
                let tag = super::record_tag(&sets, set, &record);
                read.insert(id.to_owned(), (tag, record));
            }
        }
    }
    let mut flagged = 0;
    let mut results = Vec::with_capacity(plans.len());
    for (p, i) in plans {
        flagged += p.violations.len();
        let mut r = json!({
            "index": i,
            "status": status(method(i), p.exists),
            "id": p.named.as_str(),
            "violations": p.violations,
        });
        if let Some((tag, record)) = read.remove(p.named.as_str()) {
            r["etag"] = tag.into();
            r["record"] = record;
        }
        results.push(r);
    }
    let answer = json!({ "written": true, "results": results });
    let mut reply = Reply::bytes(200, "application/json", answer.to_string().into_bytes());
    if flagged > 0 {
        reply.headers.push((super::VIOLATIONS, flagged.to_string()));
    }
    Ok(reply)
}

/// The status an operation's own request answers once written.
fn status(method: Option<Method>, existed: bool) -> u16 {
    match method {
        Some(Method::Delete) => 204,
        _ if !existed => 201,
        _ => 200,
    }
}

/// An operation's failure, as the answer lists it.
fn failed(index: usize, status: u16, message: String, errors: Vec<Value>) -> Value {
    let mut f = json!({ "index": index, "status": status, "message": message });
    if !errors.is_empty() {
        f["errors"] = Value::Array(errors);
    }
    f
}

/// One operation of the body, or why it cannot be read.
fn read_op<'a>(index: usize, op: &'a Value, sets: &'a [super::ApiSet]) -> Result<Op<'a>, Value> {
    let bad = |message: String| failed(index, 400, message, Vec::new());
    let Value::Object(op) = op else {
        return Err(bad("An operation is a JSON object".to_owned()));
    };
    if let Some(key) = op.keys().find(|k| {
        !matches!(
            k.as_str(),
            "method" | "dataset" | "id" | "record" | "ifMatch" | "graph"
        )
    }) {
        return Err(bad(format!(
            "Unknown key {key}: an operation has method, dataset, id, record, ifMatch and graph"
        )));
    }
    let method = match op.get("method").and_then(Value::as_str) {
        Some("POST") => Method::Create,
        Some("PUT") => Method::Replace,
        Some("PATCH") => Method::Change,
        Some("DELETE") => Method::Delete,
        _ => return Err(bad("method is POST, PUT, PATCH or DELETE".to_owned())),
    };
    let slug = op.get("dataset").and_then(Value::as_str).ok_or_else(|| {
        bad("dataset names the REST API's dataset, as in /v1/{dataset}".to_owned())
    })?;
    let set = find(sets, slug)
        .map_err(|HttpError(status, message)| failed(index, status, message, Vec::new()))?;
    let id = match op.get("id") {
        None => None,
        Some(Value::String(iri)) => Some(
            NamedNode::new(iri.as_str())
                .map_err(|e| bad(format!("id is not an absolute IRI: {e}")))?,
        ),
        Some(_) => return Err(bad("id is the record's IRI, as a string".to_owned())),
    };
    if id.is_none() && method != Method::Create {
        return Err(bad(
            "PUT, PATCH and DELETE name their record in id".to_owned()
        ));
    }
    let body = match (op.get("record"), method) {
        (None, Method::Delete) => Map::new(),
        (Some(_), Method::Delete) => return Err(bad("DELETE takes no record".to_owned())),
        (Some(Value::Object(map)), _) => map.clone(),
        _ => return Err(bad("record is the record's JSON object".to_owned())),
    };
    let graph = match op.get("graph") {
        None => None,
        Some(Value::String(g)) if method == Method::Create => Some(g.as_str()),
        Some(_) => return Err(bad("graph is a graph IRI, for a POST".to_owned())),
    };
    let if_match = match op.get("ifMatch") {
        None => None,
        Some(Value::String(tag)) if method != Method::Create => Some(tag.as_str()),
        Some(_) => {
            return Err(bad(
                "ifMatch is an ETag, for a PUT, PATCH or DELETE".to_owned()
            ));
        }
    };
    Ok(Op {
        method,
        set,
        id,
        body,
        graph,
        if_match,
    })
}
