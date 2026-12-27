//! Writes to the REST API (#143): records created, replaced, changed and deleted as JSON,
//! checked against the dataset's own shapes before they are written.
//!
//! - `POST /{ds}/api/v1/{dataset}`: a new record, its IRI in `id` (201, `Location`).
//! - `PUT /{ds}/api/v1/{dataset}/{id}`: the record's writable keys replaced by the body's;
//!   a key the body leaves out loses its values. Creates the record when it is missing.
//!   What a read of the record does not show stays, or the write is refused ([`super::shown`]).
//! - `PATCH /{ds}/api/v1/{dataset}/{id}`: only the keys in the body (JSON Merge Patch:
//!   `null` removes a key's values).
//! - `DELETE /{ds}/api/v1/{dataset}/{id}`: the record's type and writable keys, its other types
//!   when it has nothing else left, and the geometry node that only it had (204).
//!
//! `If-Match` with the `ETag` a read gave makes `PUT`, `PATCH` and `DELETE` refuse (412) a
//! record that changed since.
//!
//! A key is writable when its path is one predicate or the inverse of one. The values are
//! read as the record gives them: references as `{"id": …}` or the IRI, language maps, and
//! JSON numbers, booleans and strings as literals of the key's `sh:datatype`; an embedded
//! object without `id` is a new blank node with its keys' values, and the blank nodes it
//! replaces go with the blank nodes below them that nothing else links to. Before writing,
//! the record as it would be is checked against its node shape in the dataset's own shapes
//! (the generated shapes describe the data as it is, so they constrain nothing): a record
//! that does not conform is written all the same, and flagged: a dry run lists the results in
//! `violations`, a write counts them in `TripleTrail-Violations`. Only what cannot be written
//! (an unknown key, a value that is not of its datatype) is refused with 422.
//!
//! The record's triples are in the default graph; when the default graph is the union of all
//! graphs, a key's values are removed from every graph that holds them, and new values go to
//! the graph of the record's type triple (`graph`, or the default graph, for a new record).
//! What a kept RDFS or OWL 2 RL entailment infers is no value of its own (#1774): the inferred
//! graph is never written, a value that is only inferred can't be changed or removed (422, with
//! the key it follows from), and sent back as it was read it is not asserted.
//! The write is one transaction (on other stores than tripletrail, one SPARQL update), under
//! the caller's write rights. A dataset set to refuse the writes that break its shapes answers
//! one that adds a violation with `422` ([`super::refused`]). REST writes to a dataset
//! take turns, from reading the record to writing it; a SPARQL update at the same time is not
//! held back.

use super::kept::{carry, checks, record_sets};
use super::refused::Refusal;
use super::shown::{Reading, shows};
use super::{ApiSet, Field, MAX_VALUES, find, records};
use crate::View;
use crate::admin::Entry;
use crate::ogc::percent_decode;
use crate::{HttpError, Params, Reply, State};
use serde_json::{Map, Number, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tripletrail::oxigraph::model::vocab::{rdf, xsd};
use tripletrail::oxigraph::model::{
    BlankNode, Graph, GraphName, GraphNameRef, Literal, NamedNode, NamedNodeRef, NamedOrBlankNode,
    NamedOrBlankNodeRef, Quad, Term, TermRef, Triple,
};
use tripletrail::shacl::{DataGraph, Edited, Path, Shapes, StoreGraph, Triple3, Union, Validator};
use tripletrail::shapes::Reader;

const SH: &str = "http://www.w3.org/ns/shacl#";
const PROBLEM: &str = "application/problem+json";
/// The prefix of the generated shapes' IRIs (see `tripletrail::shapes::generated_shape`).
const GENERATED: &str = "urn:tripletrail:shape:";

/// What a write does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Method {
    Create,
    Replace,
    Change,
    Delete,
}

/// What a write needs besides the dataset: the body and the caller's rights.
pub(crate) struct Request<'a> {
    pub(crate) method: Method,
    pub(crate) body: &'a [u8],
    pub(crate) options: &'a tripletrail::UpdateOptions,
    /// `If-Match`: the `ETag`s the record must still have (`*`: it must exist).
    pub(crate) if_match: Option<&'a str>,
    /// A check run once this dataset's REST writes have let this one take its turn, before
    /// the record is read: the OGC API's `If-Match` on a feature (#1087).
    pub(crate) precondition: Option<&'a dyn Fn() -> Result<(), HttpError>>,
    /// The record's geometry written through a geometry way (#1087).
    pub(crate) geometry: Option<GeometryEdit>,
}

/// A geometry written through a geometry way of one or two predicates (`P`, or `P1/P2` such
/// as `geo:hasGeometry/geo:asWKT`), from the OGC API (#1087).
pub(crate) struct GeometryEdit {
    /// The way's predicates.
    pub(crate) steps: Vec<NamedNode>,
    /// The new geometry, in CRS84 or another CRS that transforms (the CSV import's, #1496);
    /// `None` removes the record's geometry.
    pub(crate) geometry: Option<tripletrail::geo::Geom>,
}

/// Answers a write to `/{ds}/api/{rest}` (see the module documentation).
#[allow(clippy::too_many_arguments)]
pub(crate) fn write(
    state: &State,
    entry: &Entry,
    rest: &[&str],
    params: &Params,
    base: &str,
    timeout: Option<Duration>,
    view: &View,
    request: &Request<'_>,
) -> Result<Reply, HttpError> {
    flagged_write(
        state,
        entry,
        rest,
        params,
        base,
        timeout,
        view,
        request,
        &mut Vec::new(),
    )
}

/// The query parameters a write of one record takes: what [`write`] accepts and the OpenAPI
/// definition lists (#1430).
pub(crate) fn params_of(method: Method) -> &'static [&'static str] {
    if method == Method::Create {
        &["graph", "timeout", "dry"]
    } else {
        &["timeout", "dry"]
    }
}

/// [`write`], with the violations of a record written that breaks its shapes in `flagged`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn flagged_write(
    state: &State,
    entry: &Entry,
    rest: &[&str],
    params: &Params,
    base: &str,
    timeout: Option<Duration>,
    view: &View,
    request: &Request<'_>,
    flagged: &mut Vec<Value>,
) -> Result<Reply, HttpError> {
    let allowed = params_of(request.method);
    if let Some((name, _)) = params
        .0
        .iter()
        .find(|(n, _)| !allowed.contains(&n.as_str()))
    {
        return Err(HttpError::bad_request(format!(
            "Unknown parameter {name}: this resource takes {}",
            allowed.join(", ")
        )));
    }
    // `dry=true` (#82): every check of the write, and nothing written.
    let dry = match params.get("dry") {
        None | Some("false") => false,
        Some("true") => true,
        Some(other) => {
            return Err(HttpError::bad_request(format!(
                "dry is true or false, not {other}"
            )));
        }
    };
    // Reading the record, checking it and writing it are one step among the REST writes to
    // this dataset: two of them must not both check against the record as it was before the
    // other.
    let lock = writer(entry.id);
    let writing = lock.lock().unwrap_or_else(|e| e.into_inner());
    let (sets, version) = record_sets(state, entry, view)?;
    let (set, id) = match (request.method, rest) {
        (Method::Create, ["v1", slug]) => (find(&sets, slug)?, None),
        (Method::Create, ["v1", _, _]) => {
            return Err(HttpError(
                405,
                "POST makes a new record in a dataset (…/v1/{dataset}); PUT or PATCH change \
                 this one"
                    .to_owned(),
            ));
        }
        (_, ["v1", slug, id]) => {
            let set = find(&sets, slug)?;
            let iri = percent_decode(id)
                .and_then(|s| NamedNode::new(s).ok())
                .ok_or_else(|| HttpError(404, format!("No record {id}")))?;
            (set, Some(iri))
        }
        (_, ["v1", _]) => {
            return Err(HttpError(
                405,
                "PUT, PATCH and DELETE change one record (…/v1/{dataset}/{id}); POST makes one"
                    .to_owned(),
            ));
        }
        _ => return Err(HttpError(405, "Only records can be written".to_owned())),
    };
    if view.rows.is_some() {
        return Err(HttpError(
            403,
            "Row-level rules limit what you see of this dataset: write it with SPARQL updates"
                .to_owned(),
        ));
    }
    let body = if request.method == Method::Delete {
        Map::new()
    } else {
        match serde_json::from_slice(request.body) {
            Ok(Value::Object(map)) => map,
            Ok(_) => return Err(HttpError::bad_request("The body must be a JSON object")),
            Err(e) => return Err(HttpError::bad_request(format!("Unreadable JSON: {e}"))),
        }
    };
    let op = Op {
        method: request.method,
        set,
        id,
        body,
        graph: params.get("graph"),
        if_match: request.if_match,
    };
    let plan = match plan(
        state,
        entry,
        &sets,
        &op,
        request.precondition,
        request.geometry.as_ref(),
        request.options,
        true,
        timeout,
        view,
    ) {
        Ok(plan) => plan,
        Err(Refused::Problem(status, title, errors)) => return Ok(problem(status, &title, errors)),
        Err(Refused::Http(e)) => return Err(e),
    };
    let Plan {
        named,
        exists,
        violations,
        ..
    } = &plan;
    let (named, exists, violations) = (named.clone(), *exists, violations.clone());
    if dry {
        may_write_plan(&plan, request.options)?;
        let refusal = would_refuse(entry, &[(set, &plan)], timeout, view)?;
        drop(writing);
        let mut answer = json!({
            "dry": true,
            "id": named.as_str(),
            "created": !exists,
            "violations": violations,
        });
        if request.method == Method::Delete {
            answer["referencedBy"] = referenced_by(entry, &named, timeout, view)?.into();
        } else {
            let inferred = inferred_values(entry, set, &named, view)?;
            if !inferred.is_empty() {
                answer["inferred"] = inferred.into();
            }
        }
        if let Some(refusal) = refusal {
            super::refused::told(&mut answer, refusal.all());
        }
        if let Some(stays) = &plan.stays {
            answer["stays"] = stays.clone();
        }
        return Ok(Reply::bytes(
            200,
            "application/json",
            answer.to_string().into_bytes(),
        ));
    }
    may_write_plan(&plan, request.options)?;
    if let Some(refusal) = commit(entry, &[(set, &plan)], request.options, timeout, view)? {
        return Ok(refusal.reply());
    }
    carry(state, entry, view, &sets, version, &[(set, &plan)]);
    drop(writing);
    if request.method == Method::Delete {
        return Ok(Reply::bytes(204, "text/plain", Vec::new()));
    }
    // The record as it is now, under the new data's shapes.
    let (sets, _) = record_sets(state, entry, view)?;
    let set = find(&sets, &set.slug)?;
    let mut record = records(
        entry,
        &sets,
        set,
        std::slice::from_ref(&named),
        None,
        timeout,
        view,
    )?
    .pop()
    .ok_or_else(|| crate::internal("a record not read back after the write"))?;
    let tag = super::record_tag(&sets, set, &record);
    if let Value::Object(map) = &mut record {
        let mut out = Map::new();
        out.insert("@context".into(), super::context(&sets, set));
        out.append(map);
        record = Value::Object(out);
    }
    let created = !exists;
    let mut reply = Reply::bytes(
        if created { 201 } else { 200 },
        super::JSON_LD,
        record.to_string().into_bytes(),
    );
    reply.headers.push(("ETag", tag));
    if !violations.is_empty() {
        reply
            .headers
            .push((VIOLATIONS, violations.len().to_string()));
    }
    *flagged = violations;
    if created {
        let id = percent_encode(named.as_str());
        reply
            .headers
            .push(("Location", format!("{base}/v1/{}/{id}", set.slug)));
    }
    Ok(reply)
}

/// One write of a record: what it does, to which dataset and record, with what body.
pub(crate) struct Op<'a> {
    pub(crate) method: Method,
    pub(crate) set: &'a ApiSet,
    /// The record named in the path (or by a batch); `None` for a new record.
    pub(crate) id: Option<NamedNode>,
    /// The record's JSON (empty for a delete).
    pub(crate) body: Map<String, Value>,
    /// `graph`: where a new record goes, on a union default graph.
    pub(crate) graph: Option<&'a str>,
    /// `If-Match`: the `ETag`s the record must still have (`*`: it must exist).
    pub(crate) if_match: Option<&'a str>,
}

/// A write worked out against the data as it is, not done yet.
pub(crate) struct Plan {
    pub(crate) named: NamedNode,
    pub(crate) exists: bool,
    /// The triples it takes away, by graph: the record's own, then embedded blank nodes left unlinked.
    removed: Vec<(GraphName, Triple)>,
    dropped: Vec<(GraphName, Triple)>,
    /// The triples it adds, to `target`.
    added: Vec<Triple>,
    target: GraphName,
    /// The shape results of the record as it would be (none for a delete): what is flagged.
    pub(crate) violations: Vec<Value>,
    /// What a delete leaves of the record: the classes it stays in and its number of values. Of any
    /// write, the nested blank nodes that it unlinks from the record and that stay (`nested`).
    pub(crate) stays: Option<Value>,
}

impl Plan {
    /// The triples it takes away, embedded blank nodes left unlinked included, by graph.
    pub(crate) fn removed(&self) -> Vec<(GraphName, Triple)> {
        self.removed.iter().chain(&self.dropped).cloned().collect()
    }
    /// The triples it adds.
    pub(crate) fn added(&self) -> &[Triple] {
        &self.added
    }

    /// Whether `t` is the record itself.
    pub(super) fn named_term(&self, t: &Term) -> bool {
        matches!(t, Term::NamedNode(n) if *n == self.named)
    }

    /// Whether it adds or removes a triple of `t`.
    pub(super) fn names(&self, t: &Term) -> bool {
        self.removed
            .iter()
            .chain(&self.dropped)
            .map(|(_, triple)| triple)
            .chain(&self.added)
            .any(|triple| triple.object == *t || Term::from(triple.subject.clone()) == *t)
    }

    /// Where `node` is in the record as it writes it: no prefix and `fields` for the record itself,
    /// `address.` and the keys of the address for a blank node it embeds there.
    pub(super) fn place_of<'f>(
        &self,
        node: &Term,
        fields: &'f [Field],
    ) -> Option<(String, &'f [Field])> {
        self.place_within(node, fields, 0)
    }

    fn place_within<'f>(
        &self,
        node: &Term,
        fields: &'f [Field],
        depth: usize,
    ) -> Option<(String, &'f [Field])> {
        if self.named_term(node) {
            return Some((String::new(), fields));
        }
        if !node.is_blank_node() || depth > 8 {
            return None;
        }
        let link = self.added.iter().find(|t| t.object == *node)?;
        let (prefix, fields) =
            self.place_within(&link.subject.clone().into(), fields, depth + 1)?;
        let link = (link.predicate.clone(), false);
        let field = fields
            .iter()
            .find(|f| f.predicate.as_ref() == Some(&link))?;
        Some((
            format!("{prefix}{}.", field.key),
            field.embed.as_deref()?.as_slice(),
        ))
    }
}

/// Why a write is refused: what is wrong per key (422, `application/problem+json`), or another error.
pub(crate) enum Refused {
    Problem(u16, String, Vec<Value>),
    Http(HttpError),
}

impl From<HttpError> for Refused {
    fn from(e: HttpError) -> Self {
        Refused::Http(e)
    }
}

/// Works out `op` against the data as it is, under the caller's view: refused when the record
/// cannot be written. The caller holds the dataset's REST write lock ([`writer`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan(
    state: &State,
    entry: &Entry,
    sets: &[ApiSet],
    op: &Op<'_>,
    precondition: Option<&dyn Fn() -> Result<(), HttpError>>,
    geometry: Option<&GeometryEdit>,
    options: &tripletrail::UpdateOptions,
    shape_check: bool,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Plan, Refused> {
    let (set, id, body) = (op.set, &op.id, &op.body);
    if view.rows.is_some() {
        return Err(HttpError(
            403,
            "Row-level rules limit what you see of this dataset: write it with SPARQL updates"
                .to_owned(),
        )
        .into());
    }
    let refuse =
        |title: &str, errors: Vec<Value>| Err(Refused::Problem(422, title.to_owned(), errors));
    let mut problems = Vec::new();
    let named = match (body.get("id"), id) {
        (None, Some(id)) => id.clone(),
        (Some(Value::String(given)), Some(id)) if given == id.as_str() => id.clone(),
        (Some(given), Some(id)) => {
            return refuse(
                "The id in the body is not the record's",
                vec![
                    json!({ "key": "id", "value": given, "message": format!("This record is {id}") }),
                ],
            );
        }
        (Some(Value::String(given)), None) => match NamedNode::new(given.as_str()) {
            Ok(n) => n,
            Err(e) => {
                return refuse(
                    "The id is not an absolute IRI",
                    vec![json!({ "key": "id", "value": given, "message": e.to_string() })],
                );
            }
        },
        (Some(given), None) => {
            return refuse(
                "The id is not an absolute IRI",
                vec![json!({ "key": "id", "value": given, "message": "Give the IRI as a string" })],
            );
        }
        // A new record without id (#82): its IRI from the dataset's `tts:iriTemplate`, else
        // `urn:uuid:…`.
        (None, None) => match new_iri(set.iri_template.as_deref(), body) {
            Ok(n) => n,
            Err(message) => {
                return refuse(
                    "The record's IRI cannot be made",
                    vec![json!({ "key": "id", "message": message })],
                );
            }
        },
    };
    if let Some(given) = body.get("type") {
        let class = set.class.as_str();
        let ok = match given {
            Value::String(t) => t == class,
            Value::Array(ts) => ts.iter().any(|t| t.as_str() == Some(class)),
            _ => false,
        };
        if !ok {
            problems.push(json!({ "key": "type", "value": given, "message": format!("Records of {} are of type {class}", set.slug) }));
        }
    }
    // The keys the write changes, with their new values and the triples of new embedded objects.
    let mut changed: Vec<(&Field, Vec<Given<'_>>)> = Vec::new();
    for (key, value) in body {
        if matches!(key.as_str(), "id" | "type" | "@context") {
            continue;
        }
        if key == "truncated" {
            problems.push(json!({ "key": key, "message": "The record was cut short when it was read: change its keys with PATCH" }));
            continue;
        }
        let Some(field) = set.fields.iter().find(|f| &f.key == key) else {
            problems.push(json!({ "key": key, "value": value, "message": format!("{} has no key {key}", set.slug) }));
            continue;
        };
        if field.predicate.is_none() {
            problems.push(json!({ "key": key, "value": value, "message": "The path of this key is not one property: it is read-only" }));
            continue;
        }
        let inverse = field
            .predicate
            .as_ref()
            .is_some_and(|(_, inverse)| *inverse);
        match given(field, value) {
            Ok(values) if inverse && values.iter().any(|v| node(&v.term).is_none()) => {
                problems.push(json!({ "key": key, "value": value, "message": "Expects IRIs: the record is their object" }));
            }
            Ok(values) => changed.push((field, values)),
            Err(message) => {
                problems.push(json!({ "key": key, "value": value, "message": message }));
            }
        }
    }
    if !problems.is_empty() {
        return refuse("The record cannot be written", problems);
    }
    // A key PUT leaves out loses its values; DELETE takes them all.
    if matches!(op.method, Method::Replace | Method::Delete) {
        for field in &set.fields {
            if field.predicate.is_some() && !changed.iter().any(|(f, _)| f.key == field.key) {
                changed.push((field, Vec::new()));
            }
        }
    }
    let exists = {
        let is = format!(
            "SELECT ?f WHERE {{ VALUES ?f {{ {named} }} {} }}",
            set.members("?f")
        );
        !crate::ogc::run(entry, &is, timeout, view)?.is_empty()
    };
    // A record of a more specific dataset (#534): POST and PUT here would write onto it, so
    // they are refused; PATCH and DELETE answer 404, as a GET does.
    if !exists && !set.excludes.is_empty() && matches!(op.method, Method::Create | Method::Replace)
    {
        let values: Vec<String> = set.excludes.iter().map(ToString::to_string).collect();
        let query = format!(
            "SELECT ?c WHERE {{ VALUES ?f {{ {named} }} VALUES ?c {{ {} }} ?f a ?c }} LIMIT 1",
            values.join(" ")
        );
        if let Some(Some(Term::NamedNode(c))) = crate::ogc::run(entry, &query, timeout, view)?
            .into_iter()
            .next()
            .and_then(|row| row.into_iter().next())
        {
            let other = sets
                .iter()
                .find(|s| s.class == c)
                .map_or_else(|| c.to_string(), |s| s.slug.clone());
            return Err(HttpError(
                409,
                format!(
                    "{named} is a record of {other}, the more specific dataset, not of {}",
                    set.slug
                ),
            )
            .into());
        }
    }
    if let Some(check) = precondition {
        check()?;
    }
    if let Some(wanted) = op.if_match {
        let current = if exists {
            records(
                entry,
                sets,
                set,
                std::slice::from_ref(&named),
                None,
                timeout,
                view,
            )?
            .pop()
            .map(|r| super::record_tag(sets, set, &r))
        } else {
            None
        };
        let matches = wanted.split(',').map(str::trim).any(|w| match &current {
            Some(tag) => {
                let w = w.strip_prefix("W/").unwrap_or(w);
                w == "*" || super::tag_matches(w, tag)
            }
            None => false,
        });
        if !matches {
            return Err(HttpError(
                412,
                match current {
                    Some(tag) => {
                        format!("The record changed since it was read: its ETag is now {tag}")
                    }
                    None => format!("No record {named} in {}", set.slug),
                },
            )
            .into());
        }
    }
    match (op.method, exists) {
        (Method::Create, true) => {
            return Err(
                HttpError(409, format!("{named} is already a record of {}", set.slug)).into(),
            );
        }
        (Method::Change | Method::Delete, false) => {
            return Err(HttpError(404, format!("No record {named} in {}", set.slug)).into());
        }
        _ => {}
    }
    let union = entry.engine.union_default_graph();
    let store = entry.engine.store();
    let subject: NamedOrBlankNodeRef<'_> = named.as_ref().into();
    let readable = |g: GraphNameRef<'_>| -> bool {
        (union || g.is_default_graph()) && view.graphs.as_ref().is_none_or(|r| r.contains(g))
    };
    // The graph the dataset's entailment is kept in: made from the data, never written here.
    let inferred = entry.engine.rdfs_entailment().map(GraphName::NamedNode);
    let type_quads = |object: Option<TermRef<'_>>| -> Result<Vec<GraphName>, HttpError> {
        let mut graphs = Vec::new();
        for q in store.quads_for_pattern(Some(subject), Some(rdf::TYPE), object, None) {
            let q = q.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
            if readable(q.graph_name.as_ref()) && inferred.as_ref() != Some(&q.graph_name) {
                graphs.push(q.graph_name);
            }
        }
        graphs.sort_by_key(|g| (!g.is_default_graph(), g.to_string()));
        Ok(graphs)
    };
    let class_term: Term = set.class.clone().into();
    // Where new values go: the graph of the record's type triple, or of the type it follows from.
    let target = match (exists, op.graph) {
        (true, _) => type_quads(Some(class_term.as_ref()))?
            .into_iter()
            .chain(type_quads(None)?)
            .next()
            .unwrap_or(GraphName::DefaultGraph),
        (false, None) => GraphName::DefaultGraph,
        (false, Some(_)) if !union => {
            return Err(HttpError::bad_request(
                "graph is for a dataset whose default graph is the union of its graphs",
            )
            .into());
        }
        (false, Some(g)) => GraphName::NamedNode(
            NamedNode::new(g)
                .map_err(|e| HttpError::bad_request(format!("graph is not an IRI: {e}")))?,
        ),
    };
    // The triples the write takes away (by graph) and adds.
    let mut removed: Vec<(GraphName, Triple)> = Vec::new();
    let mut added: Vec<Triple> = Vec::new();
    // The blank nodes whose links the write takes away, embedded or not (#2412): `goes` holds one
    // that no read shows only for a DELETE, or a key set to null.
    let mut blanks: Vec<BlankNode> = Vec::new();
    let subject_term: Term = named.clone().into();
    let reading = Reading {
        store,
        readable: &readable,
        inferred: inferred.as_ref(),
    };
    for (field, values) in changed {
        let given = body.contains_key(&field.key);
        // DELETE, and a key that PATCH sets to null, take the values that no read shows too.
        let all = op.method == Method::Delete
            || (op.method == Method::Change && body.get(&field.key) == Some(&Value::Null));
        let (predicate, inverse) = field
            .predicate
            .as_ref()
            .ok_or_else(|| crate::internal("a written field without a path"))?;
        let held = held(
            store,
            inferred.as_ref(),
            &named,
            (predicate, *inverse),
            &readable,
            view,
        )?;
        // Its own values, then the inferred ones: `matched` says which of them each value given is.
        let mut seen: HashSet<Term> = HashSet::new();
        let mut values_held: Vec<Term> = held
            .asserted
            .iter()
            .map(|q| held_value(q, *inverse))
            .filter(|v| seen.insert(v.clone()))
            .collect();
        let own = values_held.len();
        values_held.extend(held.inferred.iter().cloned());
        let matched = reading.matches(field, &values_held, &values)?;
        let back: HashSet<usize> = matched.iter().flatten().copied().collect();
        // A value that is only inferred stays whatever is written here: left out by a PUT it is
        // kept in silence, but a body that gives the key without it means to change it.
        let lost: Vec<&Term> = held
            .inferred
            .iter()
            .enumerate()
            .filter(|(k, i)| {
                !back.contains(&(own + k))
                    && !values.iter().any(|v| same_value(&v.term, i))
                    && (all || shows(field, i))
            })
            .map(|(_, i)| i)
            .collect();
        // A record without the inferred graph in its default graph is read without them: beside
        // a value of its own, which the caller did see, they are no reason to refuse.
        let known = union || held.asserted.is_empty();
        if given && known && !lost.is_empty() {
            let from = sources(
                store,
                set,
                inferred.as_ref(),
                &named,
                *inverse,
                &lost,
                &readable,
            )?;
            let shown: Vec<String> = lost.iter().take(3).map(|t| shown(t)).collect();
            let change = if from.is_empty() {
                String::new()
            } else {
                format!(": change {} instead", from.join(" or "))
            };
            problems.push(json!({
                "key": field.key,
                "value": body.get(&field.key),
                "message": format!(
                    "{} {} inferred by the entailment the dataset keeps, and can't be changed or removed here{change}",
                    shown.join(", "),
                    if lost.len() == 1 { "is" } else { "are" },
                ),
            }));
            continue;
        }
        // What the write takes away: not a value given back, nor one that no read shows.
        let goes: HashSet<&Term> = values_held[..own]
            .iter()
            .enumerate()
            .filter(|(k, v)| !back.contains(k) && (all || shows(field, v)))
            .map(|(_, v)| v)
            .collect();
        let hidden = !all && values_held[..own].iter().any(|v| !shows(field, v));
        let shown = values_held[..own].iter().any(|v| shows(field, v));
        let mut why = None;
        if field.single && hidden && !shown && !values.is_empty() {
            why = Some(
                "The key takes one value and has one that the record does not show: remove it first, with a PATCH that sets the key to null",
            );
        } else if op.method == Method::Replace && !goes.is_empty() {
            if own > MAX_VALUES {
                why = Some(
                    "The key has more values than a read gives, and PUT would delete the others: change it with PATCH",
                );
            }
            for v in &goes {
                if let (Term::BlankNode(b), Some(keys)) = (v, &field.embed)
                    && reading.hides(b, keys)?
                {
                    why = Some(
                        "The object there has data that the record does not show, and PUT would delete it: change it with SPARQL, or replace the whole object with PATCH",
                    );
                }
            }
        }
        if let Some(message) = why {
            problems.push(json!({
                "key": field.key,
                "value": body.get(&field.key),
                "message": message,
            }));
            continue;
        }
        for q in held.asserted {
            if !goes.contains(&held_value(&q, *inverse)) {
                continue;
            }
            if let (Term::BlankNode(b), false) = (&q.object, inverse) {
                blanks.push(b.clone());
            }
            removed.push((q.graph_name, Triple::new(q.subject, q.predicate, q.object)));
        }
        for (v, is) in values.into_iter().zip(matched) {
            // Given back as it was read: it stays where it is. An inferred one is not asserted.
            if is.is_some_and(|k| k < own || union)
                || (union && held.inferred.iter().any(|i| same_value(&v.term, i)))
            {
                continue;
            }
            added.extend(v.extra);
            added.push(if *inverse {
                Triple::new(
                    node(&v.term)
                        .ok_or_else(|| crate::internal("an inverse value that is a literal"))?,
                    predicate.clone(),
                    named.clone(),
                )
            } else {
                Triple::new(named.clone(), predicate.clone(), v.term)
            });
        }
    }
    if !problems.is_empty() {
        return refuse("The record cannot be written", problems);
    }
    if let Some(edit) = geometry {
        let class_crs = || {
            crate::class_crs::Geometries {
                class: &set.class,
                members: set.members("?f"),
                steps: &edit.steps,
            }
            .crs(entry, timeout, view)
        };
        geometry_change(
            store,
            &named,
            edit,
            &readable,
            &class_crs,
            &mut removed,
            &mut added,
        )?;
    }
    // A nested blank node goes with its link when nothing else links to it: its triples,
    // and those of the blank nodes below it that go too.
    let writable = |g: GraphNameRef<'_>| options.writable.as_ref().is_none_or(|w| w.contains(g));
    let (mut dropped, nested) = if blanks.is_empty() {
        (Vec::new(), 0)
    } else {
        orphans(store, &named, &removed, blanks, &|g| {
            readable(g) && writable(g)
        })?
    };
    let mut stays = None;
    match op.method {
        Method::Delete => {
            for g in type_quads(Some(class_term.as_ref()))? {
                removed.push((g, Triple::new(named.clone(), rdf::TYPE, set.class.clone())));
            }
            let may = |g: GraphNameRef<'_>| {
                readable(g)
                    && writable(g)
                    && options.deletable.as_ref().is_none_or(|d| d.contains(g))
            };
            let ignored = |g: &GraphName| inferred.as_ref() == Some(g);
            dropped.extend(own_geometries(store, &named, &removed, &may, &ignored)?);
            stays = rest_of(store, sets, &named, &mut removed, &may, &|g| {
                readable(g.as_ref()) && !ignored(g)
            })?;
        }
        _ if !exists => added.push(Triple::new(named.clone(), rdf::TYPE, set.class.clone())),
        _ => {}
    }
    if nested > 0 {
        let stays = stays.get_or_insert_with(|| match op.method {
            Method::Delete => json!({ "classes": [], "values": 0 }),
            _ => json!({}),
        });
        stays["nested"] = nested.into();
    }
    // A record that breaks its shapes is written all the same, with the violations flagged
    // in the answer: the shapes describe the data, they do not stand guard over it.
    // A batch works them out once all its records are planned, against the data as the
    // whole batch leaves it.
    let violations = if op.method == Method::Delete || !shape_check {
        Vec::new()
    } else {
        let mut gone = removed.clone();
        gone.extend(dropped.iter().cloned());
        let record = [(set, &subject_term)];
        violations(state, entry, view, &gone, &added, &record, timeout)?
            .pop()
            .unwrap_or_default()
    };
    Ok(Plan {
        named,
        exists,
        removed,
        dropped,
        added,
        target,
        violations,
        stays,
    })
}

/// What a delete leaves of the record `named` beside the quads `removed`: the classes it stays in
/// and how many values it keeps. When only types are left, in graphs that the caller may write,
/// they go too (#2212): a record of two classes is one thing, and without values nobody could
/// tell what it was.
fn rest_of(
    store: &tripletrail::store::Dataset,
    sets: &[ApiSet],
    named: &NamedNode,
    removed: &mut Vec<(GraphName, Triple)>,
    may: &dyn Fn(GraphNameRef<'_>) -> bool,
    seen: &dyn Fn(&GraphName) -> bool,
) -> Result<Option<Value>, HttpError> {
    let gone: HashSet<(&GraphName, &Triple)> = removed.iter().map(|(g, t)| (g, t)).collect();
    let mut left: Vec<(GraphName, Triple)> = Vec::new();
    for q in store.quads_for_pattern(Some(named.into()), None, None, None) {
        let q = q.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
        let t = Triple::new(q.subject, q.predicate, q.object);
        if seen(&q.graph_name) && !gone.contains(&(&q.graph_name, &t)) {
            left.push((q.graph_name, t));
        }
    }
    if left
        .iter()
        .all(|(g, t)| t.predicate == rdf::TYPE && may(g.as_ref()))
    {
        removed.append(&mut left);
        return Ok(None);
    }
    let (types, values): (HashSet<&Triple>, HashSet<&Triple>) = left
        .iter()
        .map(|(_, t)| t)
        .partition(|t| t.predicate == rdf::TYPE);
    let mut classes: Vec<(String, &str)> = types
        .iter()
        .filter_map(|t| match &t.object {
            Term::NamedNode(c) => Some(c),
            _ => None,
        })
        .map(|c| {
            let title = sets.iter().find(|s| s.class == *c).map_or_else(
                || crate::ogc::local_name(c.as_str()).to_owned(),
                |s| s.title.clone(),
            );
            (title, c.as_str())
        })
        .collect();
    classes.sort_unstable();
    let classes: Vec<Value> = classes
        .into_iter()
        .map(|(title, class)| json!({ "class": class, "title": title }))
        .collect();
    Ok(Some(json!({ "classes": classes, "values": values.len() })))
}

const GEO: &str = "http://www.opengis.net/ont/geosparql#";
const SF: &str = "http://www.opengis.net/ont/sf#";

/// Whether a node is a geometry and nothing else: it has a GeoSPARQL serialization, and no class
/// of another vocabulary, which would make it a record that a link leads to.
fn is_geometry(
    store: &tripletrail::store::Dataset,
    n: NamedOrBlankNodeRef<'_>,
) -> Result<bool, HttpError> {
    let mut written = false;
    for q in store.quads_for_pattern(Some(n), None, None, None) {
        let q = q.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
        if q.predicate == rdf::TYPE {
            let geometry = matches!(&q.object, Term::NamedNode(c)
                if c.as_str().starts_with(GEO) || c.as_str().starts_with(SF));
            if !geometry {
                return Ok(false);
            }
        }
        written |= q
            .predicate
            .as_str()
            .strip_prefix(GEO)
            .is_some_and(|p| p.starts_with("as") || p == "hasSerialization");
    }
    Ok(written)
}

/// The quads of the geometry nodes with an IRI that only the links `removed` of the record lead
/// to (#2212), when the caller `may` change all of them. A blank one goes as other nested
/// objects do ([`orphans`]).
fn own_geometries(
    store: &tripletrail::store::Dataset,
    record: &NamedNode,
    removed: &[(GraphName, Triple)],
    may: &dyn Fn(GraphNameRef<'_>) -> bool,
    ignored: &dyn Fn(&GraphName) -> bool,
) -> Result<Vec<(GraphName, Triple)>, HttpError> {
    let quads = |s: Option<NamedOrBlankNodeRef<'_>>, o: Option<TermRef<'_>>| {
        let mut out = Vec::new();
        for q in store.quads_for_pattern(s, None, o, None) {
            let q = q.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
            if !ignored(&q.graph_name) {
                out.push((q.graph_name, Triple::new(q.subject, q.predicate, q.object)));
            }
        }
        Ok::<_, HttpError>(out)
    };
    let gone: HashSet<(&GraphName, &Triple)> = removed.iter().map(|(g, t)| (g, t)).collect();
    let mut nodes: Vec<&NamedNode> = removed
        .iter()
        .filter(|(_, t)| t.subject == NamedOrBlankNode::from(record.clone()))
        .filter_map(|(_, t)| match &t.object {
            Term::NamedNode(n) if t.predicate != rdf::TYPE && n != record => Some(n),
            _ => None,
        })
        .collect();
    nodes.sort_unstable();
    nodes.dedup();
    let mut out = Vec::new();
    for n in nodes {
        if !is_geometry(store, n.into())?
            || quads(None, Some(n.into()))?
                .iter()
                .any(|(g, t)| !gone.contains(&(g, t)))
        {
            continue;
        }
        let own = quads(Some(n.into()), None)?;
        if own.iter().all(|(g, _)| may(g.as_ref())) {
            out.extend(own);
        }
    }
    Ok(out)
}

/// The values of one key of a record.
struct Held {
    /// The quads of its own values.
    asserted: Vec<Quad>,
    /// The values that are only in the graph of the kept entailment (#1774).
    inferred: Vec<Term>,
}

/// What `named` holds of a key, the `predicate` or its inverse: its values in the graphs
/// `readable`, and those that are inferred when `view` has the graph of the entailment, whether
/// or not it is part of the default graph.
fn held(
    store: &tripletrail::store::Dataset,
    inferred: Option<&GraphName>,
    named: &NamedNode,
    (predicate, inverse): (&NamedNode, bool),
    readable: &dyn Fn(GraphNameRef<'_>) -> bool,
    view: &View,
) -> Result<Held, HttpError> {
    let quads = if inverse {
        store.quads_for_pattern(None, Some(predicate.as_ref()), Some(named.into()), None)
    } else {
        store.quads_for_pattern(Some(named.into()), Some(predicate.as_ref()), None, None)
    };
    let mut asserted: Vec<Quad> = Vec::new();
    let mut only: Vec<Quad> = Vec::new();
    for q in quads {
        let q = q.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
        if inferred == Some(&q.graph_name) {
            let graph = q.graph_name.as_ref();
            if view.graphs.as_ref().is_none_or(|r| r.contains(graph)) {
                only.push(q);
            }
        } else if readable(q.graph_name.as_ref()) {
            asserted.push(q);
        }
    }
    only.retain(|i| {
        !asserted
            .iter()
            .any(|a| a.subject == i.subject && a.object == i.object)
    });
    let inferred = only
        .into_iter()
        .map(|q| if inverse { q.subject.into() } else { q.object })
        .collect();
    Ok(Held { asserted, inferred })
}

/// The value that a quad of a key, or of an inverse one, gives the record.
fn held_value(q: &Quad, inverse: bool) -> Term {
    if inverse {
        q.subject.clone().into()
    } else {
        q.object.clone()
    }
}

/// Whether two values are the same as a record's JSON gives them: the same term, or the same
/// number (`400.0` is read as a number, and sent back as `400`).
fn same_value(a: &Term, b: &Term) -> bool {
    if a == b {
        return true;
    }
    let number = |t: &Term| match t {
        Term::Literal(l) if l.datatype() != xsd::STRING && l.language().is_none() => {
            l.value().parse::<f64>().ok()
        }
        _ => None,
    };
    number(a).is_some_and(|a| number(b) == Some(a))
}

/// The keys (or IRIs) of the record's own properties with the values `lost`: what those values,
/// inferred for another key, follow from when that is a sub-property's or an inverse's.
fn sources(
    store: &tripletrail::store::Dataset,
    set: &ApiSet,
    inferred: Option<&GraphName>,
    named: &NamedNode,
    inverse: bool,
    lost: &[&Term],
    readable: &dyn Fn(GraphNameRef<'_>) -> bool,
) -> Result<Vec<String>, HttpError> {
    let mut out: Vec<String> = Vec::new();
    for value in lost {
        let own = (Some(named.into()), Some(value.as_ref()));
        let link = subject(value).map(|v| (Some(v), Some(TermRef::from(named))));
        let ways = if inverse {
            [link.map(|l| (l, true)), None]
        } else {
            [Some((own, false)), link.map(|l| (l, true))]
        };
        for ((s, o), inverse) in ways.into_iter().flatten() {
            for q in store.quads_for_pattern(s, None, o, None) {
                let q = q.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
                if inferred == Some(&q.graph_name) || !readable(q.graph_name.as_ref()) {
                    continue;
                }
                let key = set
                    .fields
                    .iter()
                    .find(|f| f.predicate.as_ref() == Some(&(q.predicate.clone(), inverse)))
                    .map_or_else(|| q.predicate.to_string(), |f| f.key.clone());
                if !out.contains(&key) {
                    out.push(key);
                }
            }
        }
    }
    out.sort_unstable();
    Ok(out)
}

/// A value in a message.
fn shown(t: &Term) -> String {
    match t {
        Term::Literal(l) => format!("“{}”", l.value()),
        t => t.to_string(),
    }
}

/// The values of the record that are only inferred (#1774), per key: the `values` as text, the
/// keys they follow from (`from`), and whether the key has no value of its own (`only`).
fn inferred_values(
    entry: &Entry,
    set: &ApiSet,
    named: &NamedNode,
    view: &View,
) -> Result<Map<String, Value>, HttpError> {
    let mut out = Map::new();
    let Some(graph) = entry.engine.rdfs_entailment().map(GraphName::NamedNode) else {
        return Ok(out);
    };
    let store = entry.engine.store();
    let union = entry.engine.union_default_graph();
    let readable = |g: GraphNameRef<'_>| -> bool {
        (union || g.is_default_graph()) && view.graphs.as_ref().is_none_or(|r| r.contains(g))
    };
    for field in &set.fields {
        let Some((predicate, inverse)) = &field.predicate else {
            continue;
        };
        let held = held(
            store,
            Some(&graph),
            named,
            (predicate, *inverse),
            &readable,
            view,
        )?;
        if held.inferred.is_empty() {
            continue;
        }
        let lost: Vec<&Term> = held.inferred.iter().collect();
        let from = sources(store, set, Some(&graph), named, *inverse, &lost, &readable)?;
        let values: Vec<String> = lost
            .iter()
            .map(|t| match t {
                Term::Literal(l) => l.value().to_owned(),
                Term::NamedNode(n) => n.as_str().to_owned(),
                t => t.to_string(),
            })
            .collect();
        out.insert(
            field.key.clone(),
            json!({ "values": values, "from": from, "only": held.asserted.is_empty() }),
        );
    }
    Ok(out)
}

/// Refuses `plan` when it changes a graph the caller may not write.
pub(crate) fn may_write_plan(
    plan: &Plan,
    options: &tripletrail::UpdateOptions,
) -> Result<(), HttpError> {
    let writable = |g: GraphNameRef<'_>| options.writable.as_ref().is_none_or(|w| w.contains(g));
    for g in plan
        .removed
        .iter()
        .chain(&plan.dropped)
        .map(|(g, _)| g)
        .chain(std::iter::once(&plan.target))
    {
        if !writable(g.as_ref()) {
            return Err(HttpError(
                403,
                match g {
                    GraphName::DefaultGraph => "You may not write to the default graph".to_owned(),
                    g => format!("You may not write to the graph {g}"),
                },
            ));
        }
    }
    // A caller that may only add to a graph (#1520) removes nothing from it: a create, or a
    // change that only adds values, passes; a replace, a changed value or a delete does not.
    if let Some(deletable) = &options.deletable
        && let Some((g, _)) = plan
            .removed
            .iter()
            .chain(&plan.dropped)
            .find(|(g, _)| !deletable.contains(g.as_ref()))
    {
        return Err(HttpError(
            403,
            format!(
                "The write removes or replaces values in {g}, to which you may only add: \
                 create records, or add values"
            ),
        ));
    }
    Ok(())
}

/// Writes `writes` as one transaction: on the tripletrail store exactly their quads, on other
/// stores one SPARQL update (which removes an embedded blank node's link only). Answers the
/// refusal when the dataset refuses writes that break its shapes and this is one.
pub(crate) fn commit(
    entry: &Entry,
    writes: &[(&ApiSet, &Plan)],
    options: &tripletrail::UpdateOptions,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Option<Refusal>, HttpError> {
    let (engine, _deadline) = crate::with_deadline(&entry.engine, timeout);
    let done = if matches!(engine.store(), tripletrail::store::Dataset::TripleTrail(_)) {
        // A blank node can't be named in SPARQL.
        let changes = changes(writes);
        if changes.is_empty() {
            return Ok(None);
        }
        engine.change_quads(changes)
    } else {
        let updates: Vec<String> = writes
            .iter()
            .filter_map(|(_, p)| update_text(&p.removed, &p.added, &p.target))
            .collect();
        if updates.is_empty() {
            return Ok(None);
        }
        engine.update_with_options(&updates.join(" ;\n"), options)
    };
    super::refused::outcome(done, writes, view)
}

/// The refusal that [`commit`] would answer, for a dry run.
pub(crate) fn would_refuse(
    entry: &Entry,
    writes: &[(&ApiSet, &Plan)],
    timeout: Option<Duration>,
    view: &View,
) -> Result<Option<Refusal>, HttpError> {
    if !entry.engine.checks_writes() {
        return Ok(None);
    }
    let (engine, _deadline) = crate::with_deadline(&entry.engine, timeout);
    super::refused::outcome(engine.check_changes(changes(writes)), writes, view)
}

/// The quads that `writes` remove (`false`) and add (`true`).
fn changes(writes: &[(&ApiSet, &Plan)]) -> Vec<(bool, Quad)> {
    let mut changes = Vec::new();
    for (_, plan) in writes {
        changes.extend(
            plan.removed
                .iter()
                .chain(&plan.dropped)
                .map(|(g, t)| (false, t.clone().in_graph(g.clone()))),
        );
        changes.extend(
            plan.added
                .iter()
                .map(|t| (true, t.clone().in_graph(plan.target.clone()))),
        );
    }
    changes
}

/// The links to `named` other than its type that a delete leaves behind.
pub(crate) fn referenced_by(
    entry: &Entry,
    named: &NamedNode,
    timeout: Option<Duration>,
    view: &View,
) -> Result<u64, HttpError> {
    let count = format!(
        "SELECT (COUNT(*) AS ?n) WHERE {{ ?s ?p {named} FILTER(?p != <{}>) }}",
        rdf::TYPE.as_str()
    );
    Ok(crate::ogc::run(entry, &count, timeout, view)?
        .first()
        .and_then(|row| row.first().cloned().flatten())
        .and_then(|t| match t {
            Term::Literal(l) => l.value().parse::<u64>().ok(),
            _ => None,
        })
        .unwrap_or(0))
}

/// What writing `edit` takes away from the record `named` and adds (#1087). The new literal
/// is in the CRS of the one it replaces, and `class_crs` when there is none (#1747), so data
/// kept in a projected CRS stays in it. Through `P1/P2` the record's existing geometry node keeps its other
/// triples; a record without one gets a new blank node.
fn geometry_change(
    store: &tripletrail::store::Dataset,
    named: &NamedNode,
    edit: &GeometryEdit,
    readable: &dyn Fn(GraphNameRef<'_>) -> bool,
    class_crs: &dyn Fn() -> Result<tripletrail::geo::Crs, HttpError>,
    removed: &mut Vec<(GraphName, Triple)>,
    added: &mut Vec<Triple>,
) -> Result<(), HttpError> {
    use tripletrail::geo::{geom_literal, parse_wkt_literal_uncached};
    let read = |s: NamedOrBlankNodeRef<'_>, p: &NamedNode| -> Result<Vec<Quad>, HttpError> {
        let mut out = Vec::new();
        for q in store.quads_for_pattern(Some(s), Some(p.as_ref()), None, None) {
            let q = q.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
            if readable(q.graph_name.as_ref()) {
                out.push(q);
            }
        }
        Ok(out)
    };
    let (holder, last): (NamedOrBlankNode, &NamedNode) = match edit.steps.as_slice() {
        [p] => (named.clone().into(), p),
        [first, last] => {
            let link = read(named.as_ref().into(), first)?
                .into_iter()
                .find_map(|q| node(&q.object));
            match link {
                Some(n) => (n, last),
                None => {
                    if edit.geometry.is_none() {
                        return Ok(());
                    }
                    let b: NamedOrBlankNode = BlankNode::default().into();
                    added.push(Triple::new(named.clone(), first.clone(), b.clone()));
                    (b, last)
                }
            }
        }
        _ => return Err(crate::internal("a geometry way of more than two steps")),
    };
    let old = read(holder.as_ref(), last)?;
    let own = old
        .iter()
        .find_map(|q| parse_wkt_literal_uncached(&q.object))
        .map(|g| g.crs.clone());
    for q in old {
        removed.push((q.graph_name, Triple::new(q.subject, q.predicate, q.object)));
    }
    if let Some(g) = &edit.geometry {
        let (crs, whose) = match own {
            Some(crs) => (crs, "the coordinate system of the geometry it replaces"),
            None => (
                class_crs()?,
                "the coordinate system of the class's geometries",
            ),
        };
        let moved = brought_to(g, &crs).map_err(|why| {
            HttpError(
                422,
                format!(
                    "The geometry cannot be written in {}, {whose}: {why}",
                    super::import_geometry::crs_name(&crs)
                ),
            )
        })?;
        added.push(Triple::new(holder, last.clone(), geom_literal(&moved)));
    }
    Ok(())
}

/// Whether the record `named` has the geometry `new` already, and no other, through `steps`
/// (#2420): the same coordinates in the coordinate system of the one it has, or the same place to
/// about a centimetre when the new one is in another.
pub(super) fn has_geometry(
    entry: &Entry,
    view: &View,
    named: &NamedNode,
    steps: &[NamedNode],
    new: &tripletrail::geo::Geom,
) -> Result<bool, HttpError> {
    use geo::CoordsIter;
    use tripletrail::geo::{Crs, parse_wkt_literal_uncached, transform_geom};
    /// Degrees, about a centimetre, as the OGC API compares them.
    const NEAR: f64 = 1.000_000_1e-7;
    let union = entry.engine.union_default_graph();
    let store = entry.engine.store();
    let mut at: Vec<Term> = vec![named.clone().into()];
    for step in steps {
        let mut next = Vec::new();
        for s in at.iter().filter_map(node) {
            for q in store.quads_for_pattern(Some(s.as_ref()), Some(step.as_ref()), None, None) {
                let q = q.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
                let g = q.graph_name.as_ref();
                if (union || g.is_default_graph())
                    && view.graphs.as_ref().is_none_or(|r| r.contains(g))
                {
                    next.push(q.object);
                }
            }
        }
        at = next;
    }
    let [old] = at.as_slice() else {
        return Ok(false);
    };
    let Some(old) = parse_wkt_literal_uncached(old) else {
        return Ok(false);
    };
    if old.crs == new.crs {
        return Ok(old.geometry == new.geometry && old.zm == new.zm && old.surface == new.surface);
    }
    if [&*old, new]
        .iter()
        .any(|g| g.zm.is_some() || g.surface.is_some())
    {
        return Ok(false);
    }
    let (Some(a), Some(b)) = (
        transform_geom(&old, &Crs::Crs84),
        transform_geom(new, &Crs::Crs84),
    ) else {
        return Ok(false);
    };
    Ok(
        std::mem::discriminant(&a.geometry) == std::mem::discriminant(&b.geometry)
            && a.geometry.coords_count() == b.geometry.coords_count()
            && a.geometry
                .coords_iter()
                .zip(b.geometry.coords_iter())
                .all(|(a, b)| (a.x - b.x).abs() <= NEAR && (a.y - b.y).abs() <= NEAR),
    )
}

/// `g` in `crs`, or why it cannot be. A projection has an answer far outside its area too, one
/// that does not lead back to where the geometry is: that is refused.
fn brought_to(
    g: &tripletrail::geo::Geom,
    crs: &tripletrail::geo::Crs,
) -> Result<tripletrail::geo::Geom, &'static str> {
    use geo::CoordsIter;
    use tripletrail::geo::{Crs, transform_geom};
    /// Degrees, about 10 cm.
    const NEAR: f64 = 1e-6;
    if g.crs == *crs {
        return Ok(g.clone());
    }
    if !tripletrail::geo::is_supported_crs(crs) {
        return Err("TripleTrail cannot convert to that system");
    }
    const OUTSIDE: &str = "it lies outside the area that system can hold";
    let moved = transform_geom(g, crs).ok_or(OUTSIDE)?;
    let there = transform_geom(g, &Crs::Crs84).ok_or(OUTSIDE)?;
    let back = transform_geom(&moved, &Crs::Crs84).ok_or(OUTSIDE)?;
    let same = there
        .geometry
        .coords_iter()
        .zip(back.geometry.coords_iter())
        .all(|(a, b)| (a.x - b.x).abs() < NEAR && (a.y - b.y).abs() < NEAR);
    if same { Ok(moved) } else { Err(OUTSIDE) }
}

/// A new record's IRI (#82): `template` with `{uuid}` a random UUID and `{key}` the body's
/// value of `key`, percent-encoded; without a template, `urn:uuid:` and a random UUID.
fn new_iri(template: Option<&str>, body: &Map<String, Value>) -> Result<NamedNode, String> {
    let uuid = {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).map_err(|e| format!("No random numbers: {e}"))?;
        b[6] = (b[6] & 0x0f) | 0x40;
        b[8] = (b[8] & 0x3f) | 0x80;
        let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
        format!(
            "{}-{}-{}-{}-{}",
            &h[0..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..32]
        )
    };
    let Some(template) = template else {
        return NamedNode::new(format!("urn:uuid:{uuid}")).map_err(|e| e.to_string());
    };
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let end = rest[start..]
            .find('}')
            .ok_or_else(|| format!("tts:iriTemplate {template} has an unclosed {{"))?;
        let name = &rest[start + 1..start + end];
        if name == "uuid" {
            out.push_str(&uuid);
        } else {
            let value = match body.get(name) {
                Some(Value::String(v)) if !v.is_empty() => v.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => return Err(format!("The IRI is made from {name}: give it a value")),
            };
            out.push_str(&percent_encode(&value));
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    NamedNode::new(out.as_str()).map_err(|e| format!("The IRI {out} is not valid: {e}"))
}

/// The lock the REST writes to a dataset take (by [`Entry::id`]).
pub(crate) fn writer(dataset: u64) -> Arc<Mutex<()>> {
    static WRITERS: Mutex<Option<HashMap<u64, Arc<Mutex<()>>>>> = Mutex::new(None);
    let mut writers = WRITERS.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        writers
            .get_or_insert_with(HashMap::new)
            .entry(dataset)
            .or_default(),
    )
}

/// The most blank nodes one write looks at below the blank nodes it unlinks.
const MAX_BELOW: usize = 100_000;

/// The quads of the blank nodes that `links` (the record's triples the write removes) leave
/// unlinked: of `blanks`, and of the blank nodes below them, those that nothing else links
/// to, in any graph, once those links and the quads of the other unlinked blank nodes are
/// gone (so a cycle among them goes too). A blank node with a quad in a graph where `may`
/// says no stays, with the blank nodes it links to. Beside the quads, how many of `blanks` stay.
pub(crate) fn orphans(
    store: &tripletrail::store::Dataset,
    record: &NamedNode,
    links: &[(GraphName, Triple)],
    blanks: Vec<BlankNode>,
    may: &dyn Fn(GraphNameRef<'_>) -> bool,
) -> Result<(Vec<(GraphName, Triple)>, usize), HttpError> {
    let failed = |e| HttpError::from(tripletrail::Error::from(e));
    let links: HashSet<(&GraphName, &Triple)> = links.iter().map(|(g, t)| (g, t)).collect();
    // The blank nodes below, with their quads out and in.
    let mut out: HashMap<BlankNode, Vec<Quad>> = HashMap::new();
    let mut into: HashMap<BlankNode, Vec<Quad>> = HashMap::new();
    let unlinked: HashSet<BlankNode> = blanks.iter().cloned().collect();
    let mut next = blanks;
    while let Some(b) = next.pop() {
        if out.contains_key(&b) {
            continue;
        }
        if out.len() >= MAX_BELOW {
            return Err(HttpError(
                413,
                format!(
                    "The nested objects this write unlinks reach more than {MAX_BELOW} blank nodes: change them with SPARQL"
                ),
            ));
        }
        let mut quads = Vec::new();
        for q in store.quads_for_pattern(Some(b.as_ref().into()), None, None, None) {
            let q = q.map_err(failed)?;
            if let Term::BlankNode(c) = &q.object {
                next.push(c.clone());
            }
            quads.push(q);
        }
        let mut incoming = Vec::new();
        for q in store.quads_for_pattern(None, None, Some(b.as_ref().into()), None) {
            incoming.push(q.map_err(failed)?);
        }
        out.insert(b.clone(), quads);
        into.insert(b, incoming);
    }
    // Those that go: take away, until none is left to take, each that something staying
    // links to, or that has a quad in a graph the caller may not change.
    let mut going: HashSet<BlankNode> = out.keys().cloned().collect();
    loop {
        let stays: Vec<BlankNode> = going
            .iter()
            .filter(|b| {
                out[*b].iter().any(|q| !may(q.graph_name.as_ref()))
                    || into[*b].iter().any(|q| {
                        let from_going = matches!(&q.subject, NamedOrBlankNode::BlankNode(s) if going.contains(s));
                        let unlinked = matches!(&q.subject, NamedOrBlankNode::NamedNode(s) if s == record)
                            && links.contains(&(
                                &q.graph_name,
                                &Triple::new(q.subject.clone(), q.predicate.clone(), q.object.clone()),
                            ));
                        !from_going && !unlinked
                    })
            })
            .cloned()
            .collect();
        if stays.is_empty() {
            break;
        }
        for b in stays {
            going.remove(&b);
        }
    }
    let mut dropped: Vec<(GraphName, Triple)> = going
        .iter()
        .flat_map(|b| &out[b])
        .map(|q| {
            (
                q.graph_name.clone(),
                Triple::new(q.subject.clone(), q.predicate.clone(), q.object.clone()),
            )
        })
        .collect();
    dropped.sort_by_cached_key(|(g, t)| (g.to_string(), t.to_string()));
    let stay = unlinked.iter().filter(|b| !going.contains(*b)).count();
    Ok((dropped, stay))
}

/// An IRI or blank node as a subject.
fn node(t: &Term) -> Option<NamedOrBlankNode> {
    match t {
        Term::NamedNode(n) => Some(n.clone().into()),
        Term::BlankNode(b) => Some(b.clone().into()),
        _ => None,
    }
}

/// `application/problem+json` (RFC 9457), with what is wrong per key.
fn problem(status: u16, title: &str, errors: Vec<Value>) -> Reply {
    Reply::bytes(
        status,
        PROBLEM,
        json!({ "title": title, "status": status, "errors": errors })
            .to_string()
            .into_bytes(),
    )
}

/// Every character but the unreserved ones percent-encoded, slashes too.
pub(crate) fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One value a write gives of a key.
pub(super) struct Given<'a> {
    pub(super) term: Term,
    /// Its JSON; `None` for text by language, whose term says it all.
    pub(super) json: Option<&'a Value>,
    /// The triples of a new embedded object.
    extra: Vec<Triple>,
}

/// A key's values from its JSON, as a record gives them.
pub(super) fn given<'a>(field: &Field, value: &'a Value) -> Result<Vec<Given<'a>>, String> {
    if field.lang() {
        return match value {
            Value::Null => Ok(Vec::new()),
            Value::Object(map) => {
                let mut out = Vec::new();
                for (lang, texts) in map {
                    let texts: Vec<&Value> = match texts {
                        Value::Array(a) => a.iter().collect(),
                        one => vec![one],
                    };
                    for text in texts {
                        let Some(text) = text.as_str() else {
                            return Err(format!("The text for {lang} must be a string"));
                        };
                        let term = if lang == "@none" {
                            Literal::new_simple_literal(text).into()
                        } else {
                            Literal::new_language_tagged_literal(text, lang)
                                .map_err(|e| format!("{lang} is not a language tag: {e}"))?
                                .into()
                        };
                        out.push(Given {
                            term,
                            json: None,
                            extra: Vec::new(),
                        });
                    }
                }
                Ok(out)
            }
            _ => Err("Expects text by language tag: {\"en\": \"…\"}".to_owned()),
        };
    }
    let values: Vec<&Value> = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Array(values) => values.iter().collect(),
        one => vec![one],
    };
    if field.single && values.len() > 1 {
        return Err("Takes one value".to_owned());
    }
    values
        .into_iter()
        .map(|json| {
            let mut extra = Vec::new();
            Ok(Given {
                term: term(field, json, &mut extra)?,
                json: Some(json),
                extra,
            })
        })
        .collect()
}

/// One value of a key.
fn term(field: &Field, value: &Value, extra: &mut Vec<Triple>) -> Result<Term, String> {
    if let (Some(keys), Value::Object(map)) = (&field.embed, value)
        && !map.contains_key("@value")
    {
        return match map.get("id") {
            // A resource that is no dataset's record: only the link is written.
            Some(Value::String(iri)) => NamedNode::new(iri.as_str())
                .map(Into::into)
                .map_err(|e| format!("{iri} is not an absolute IRI: {e}")),
            Some(_) => Err("id must be an IRI".to_owned()),
            None => blank(field, keys, map, extra).map(Into::into),
        };
    }
    if field.iri {
        let iri = match value {
            Value::String(s) => s.as_str(),
            Value::Object(map) => map
                .get("id")
                .and_then(Value::as_str)
                .ok_or("A reference needs its IRI as id")?,
            _ => return Err("Expects an IRI".to_owned()),
        };
        return NamedNode::new(iri)
            .map(Into::into)
            .map_err(|e| format!("{iri} is not an absolute IRI: {e}"));
    }
    let number = |n: &Number, d: NamedNodeRef<'_>| {
        crate::json_number::lexical(n, d)
            .ok_or_else(|| format!("{n} is too large or too small for a number of {d}"))
    };
    let lexical = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Object(map) if map.contains_key("@value") => {
            // A JSON-LD value object.
            let text = match &map["@value"] {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            if let Some(lang) = map.get("@language").and_then(Value::as_str) {
                return Literal::new_language_tagged_literal(text, lang)
                    .map(Into::into)
                    .map_err(|e| format!("{lang} is not a language tag: {e}"));
            }
            if let Some(t) = map.get("@type").and_then(Value::as_str) {
                let t = NamedNode::new(t).map_err(|e| format!("@type is not an IRI: {e}"))?;
                let text = match &map["@value"] {
                    Value::Number(n) => number(n, t.as_ref())?,
                    _ => text,
                };
                return checked(Literal::new_typed_literal(text, t));
            }
            text
        }
        _ => return Err("Expects a string, a number or a boolean".to_owned()),
    };
    // Among several datatypes (#1715, #1839), the narrowest that takes the text: 18 stays a
    // whole number beside 3.5, and 2026-12-24 a date beside 2026-12-24T08:00:00Z.
    if let Some(literal) = field
        .several
        .iter()
        .filter_map(|d| {
            let text = match value {
                // 1.0 beside whole numbers is a decimal, 1e2 a whole number.
                Value::Number(n) if *d == xsd::INTEGER && n.as_str().contains('.') => return None,
                Value::Number(n) => number(n, d.as_ref()).ok()?,
                _ => lexical.clone(),
            };
            Some(Literal::new_typed_literal(text, d.clone()))
        })
        .find(|l| tripletrail::shacl::has_datatype(l, l.datatype().as_str()))
    {
        return Ok(literal.into());
    }
    let datatype = match (&field.datatype, value) {
        (Some(d), _) => d.clone(),
        (None, Value::Number(n)) if !n.is_f64() => xsd::INTEGER.into_owned(),
        (None, Value::Number(_)) => xsd::DOUBLE.into_owned(),
        (None, Value::Bool(_)) => xsd::BOOLEAN.into_owned(),
        (None, _) => xsd::STRING.into_owned(),
    };
    if datatype == xsd::STRING && !value.is_string() {
        return Err("Expects a string".to_owned());
    }
    if field.dates_and_times() {
        let mut forms: Vec<&str> = field
            .several
            .iter()
            .map(|d| match d.as_ref() {
                xsd::G_YEAR => "a year (2026)",
                xsd::G_YEAR_MONTH => "a month (2026-12)",
                xsd::DATE => "a date (2026-12-24)",
                _ => "a date and time (2026-12-24T08:00:00Z)",
            })
            .collect();
        forms.dedup();
        let last = forms.pop().unwrap_or_default();
        let forms = match forms.is_empty() {
            true => last.to_owned(),
            false => format!("{} or {last}", forms.join(", ")),
        };
        return Err(format!("{lexical} is not {forms}"));
    }
    let lexical = match value {
        Value::Number(n) => number(n, datatype.as_ref())?,
        _ => lexical,
    };
    checked(Literal::new_typed_literal(lexical, datatype))
}

/// A new blank node for an embedded object, with the triples of its keys in `extra`. It is
/// of the key's `sh:class` when the object gives no `type`.
fn blank(
    field: &Field,
    keys: &[Field],
    map: &Map<String, Value>,
    extra: &mut Vec<Triple>,
) -> Result<BlankNode, String> {
    let b = BlankNode::default();
    let types: Vec<&Value> = match map.get("type") {
        None => Vec::new(),
        Some(Value::Array(types)) => types.iter().collect(),
        Some(one) => vec![one],
    };
    for t in &types {
        let t = t.as_str().ok_or("type must be an IRI")?;
        let t = NamedNode::new(t).map_err(|e| format!("type {t} is not an absolute IRI: {e}"))?;
        extra.push(Triple::new(b.clone(), rdf::TYPE, t));
    }
    if types.is_empty()
        && let Some(class) = &field.class
    {
        extra.push(Triple::new(b.clone(), rdf::TYPE, class.clone()));
    }
    for (key, value) in map {
        if matches!(key.as_str(), "type" | "@context") {
            continue;
        }
        let Some(inner) = keys.iter().find(|k| &k.key == key) else {
            return Err(format!(
                "An embedded object of {} has no key {key}",
                field.key
            ));
        };
        let Some((predicate, inverse)) = &inner.predicate else {
            return Err(format!(
                "{key}: the path of this key is not one property: it is read-only"
            ));
        };
        for v in given(inner, value).map_err(|e| format!("{key}: {e}"))? {
            extra.extend(v.extra);
            let v = v.term;
            extra.push(if *inverse {
                let Some(s) = node(&v) else {
                    return Err(format!("{key}: expects IRIs: the object is their object"));
                };
                Triple::new(s, predicate.clone(), b.clone())
            } else {
                Triple::new(b.clone(), predicate.clone(), v)
            });
        }
    }
    Ok(b)
}

/// A literal, unless its text is not one of its datatype.
fn checked(literal: Literal) -> Result<Term, String> {
    if tripletrail::shacl::has_datatype(&literal, literal.datatype().as_str()) {
        Ok(literal.into())
    } else {
        Err(format!(
            "{} is not a valid {}",
            literal.value(),
            literal.datatype().as_str()
        ))
    }
}

/// The header that counts the violations of a record written that breaks its shapes.
pub(crate) const VIOLATIONS: &str = "TripleTrail-Violations";

/// The `constraint` of the one item that stands for the violations when the shapes can't be
/// compiled, so that nothing was checked.
const NOT_CHECKED: &str = "notChecked";

/// The violations of each of `records` (its dataset and the record) as the data would be once
/// `removed` is taken away and `added` added, against its node shape in the dataset's own
/// shapes, as errors by key (empty when it conforms; one [`NOT_CHECKED`] item when the shapes
/// don't compile). The shapes are compiled once for all. A check that takes longer than
/// `timeout` is the timeout's 503, before anything is written.
pub(crate) fn violations(
    state: &State,
    entry: &Entry,
    view: &View,
    removed: &[(GraphName, Triple)],
    added: &[Triple],
    records: &[(&ApiSet, &Term)],
    timeout: Option<Duration>,
) -> Result<Vec<Vec<Value>>, HttpError> {
    let mut out = vec![Vec::new(); records.len()];
    if records.is_empty() {
        return Ok(out);
    }
    let checks = checks(state, entry, view, || {
        let projected = crate::shapes::projected(state, entry, Reader::RestApi, view)?;
        let declared = crate::shapes::declared(state, entry, Reader::RestApi)?.unwrap_or_default();
        Ok(own(&projected, &declared))
    })?;
    let mut roots: Vec<Term> = records.iter().map(|(set, _)| set.node.clone()).collect();
    roots.sort_by_key(ToString::to_string);
    roots.dedup();
    let of: Vec<String> = roots.iter().map(ToString::to_string).collect();
    let known = checks.compiled().get(&of).cloned();
    let compiled = match known.map_or_else(
        || Shapes::compile_with(&checks.shapes, &roots).map(Arc::new),
        Ok,
    ) {
        Ok(compiled) => {
            let mut kept = checks.compiled();
            // A batch may ask for any classes together.
            if kept.len() >= 64 {
                kept.clear();
            }
            kept.insert(of, Arc::clone(&compiled));
            compiled
        }
        // Never an empty list, which reads as "conforms" (#1723): the records were not checked.
        Err(e) => {
            for errors in &mut out {
                errors.push(json!({
                    "constraint": NOT_CHECKED,
                    "message": format!(
                        "Not checked against the shapes, because they can't be used: {e}"
                    ),
                }));
            }
            return Ok(out);
        }
    };
    let union = entry.engine.union_default_graph();
    let store = entry.engine.store();
    // The graphs the records are read from.
    let graphs: Vec<StoreGraph> = if !union {
        vec![StoreGraph::new(store, GraphNameRef::DefaultGraph)]
    } else if let (None, tripletrail::store::Dataset::TripleTrail(s)) = (&view.graphs, store) {
        // All graphs, read as one.
        vec![StoreGraph::of_snapshot(&s.snapshot(), None)]
    } else {
        let mut names = vec![GraphName::DefaultGraph];
        if let Ok(named) = store.named_graphs() {
            names.extend(named.into_iter().map(GraphName::from));
        }
        names
            .iter()
            .filter(|g| view.graphs.as_ref().is_none_or(|r| r.contains(g.as_ref())))
            .map(|g| StoreGraph::new(store, g.as_ref()))
            .collect()
    };
    let readers: Vec<&dyn DataGraph> = graphs.iter().map(|g| g as _).collect();
    let base = Union(readers);
    let mut graph = Graph::new();
    for t in added {
        graph.insert(t);
    }
    let removed: Vec<Triple3> = removed
        .iter()
        .map(|(_, t)| {
            (
                t.subject.clone().into(),
                t.predicate.clone(),
                t.object.clone(),
            )
        })
        .collect();
    let edited = Edited::new(&base, removed, graph);
    let (engine, _deadline) = crate::with_deadline(&entry.engine, timeout);
    let evaluator = engine.shape_evaluator();
    let validator = Validator::new(&compiled, &edited).with_evaluator(&evaluator);
    for ((set, focus), errors) in records.iter().zip(out.iter_mut()) {
        let Some(shape) = compiled.shape(&set.node) else {
            continue;
        };
        explain(
            &validator,
            &compiled,
            &checks.shapes,
            focus,
            shape,
            &set.fields,
            "",
            0,
            view.language(),
            errors,
        );
        if let Some(e) = validator.take_error() {
            if engine.is_cancelled() {
                return Err(HttpError(503, crate::TIMED_OUT.to_owned()));
            }
            return Err(HttpError(500, format!("Checking the record failed: {e}")));
        }
    }
    Ok(out)
}

/// An embedded object that fails its `sh:node`: the object, its key's keys, and the node
/// shapes.
type Inside<'f> = (Term, &'f [Field], Vec<Term>);

/// The violations of `focus` against `shape` as errors, with their key (in `fields`, after
/// `prefix`). An embedded object that fails its `sh:node` is explained key by key.
#[allow(clippy::too_many_arguments)]
fn explain(
    validator: &Validator<'_>,
    compiled: &Shapes,
    shapes: &Graph,
    focus: &Term,
    shape: tripletrail::shacl::ShapeId,
    fields: &[Field],
    prefix: &str,
    depth: usize,
    lang: &str,
    errors: &mut Vec<Value>,
) {
    let violation = Term::from(NamedNode::new_unchecked(format!("{SH}Violation")));
    let node = NamedNode::new_unchecked(format!("{SH}node"));
    let mut found: Vec<(Map<String, Value>, Option<Inside<'_>>)> = Vec::new();
    validator.report_focus(focus, shape, &mut |r| {
        if *r.severity != violation {
            return;
        }
        let field = r.result_path.as_deref().and_then(|p| field_at(fields, p));
        let constraint = constraint_name(&r.source_constraint_component);
        let mut e = Map::new();
        if let Some(field) = field {
            e.insert("key".into(), format!("{prefix}{}", field.key).into());
        }
        // A new blank node has no name worth giving.
        if let Some(v) = r.value.as_ref().filter(|v| !v.is_blank_node()) {
            e.insert(
                "value".into(),
                crate::ogc::value(v).unwrap_or_else(|| v.to_string().into()),
            );
        }
        // In the reader's language, as labels are (#2007).
        let message = r
            .message_by(|l| crate::tiles::label_rank(l, lang))
            .map(str::to_owned);
        let nested = match (&r.value, field.and_then(|f| f.embed.as_deref())) {
            (Some(v), Some(keys)) if constraint == "sh:node" && message.is_none() => {
                let targets: Vec<Term> = match subject(r.source_shape) {
                    Some(s) => shapes
                        .objects_for_subject_predicate(s, &node)
                        .map(TermRef::into_owned)
                        .collect(),
                    None => Vec::new(),
                };
                Some((v.clone(), keys.as_slice(), targets))
            }
            _ => None,
        };
        let of = subject(r.source_shape);
        let name = super::sentence::name(
            field,
            of.map(|p| (shapes, p)),
            r.result_path.as_deref(),
            lang,
        );
        let message = message.unwrap_or_else(|| {
            let asks = of.map_or_else(Vec::new, |p| super::sentence::parameters(shapes, p));
            super::sentence::sentence(&constraint, &asks, name.as_deref(), r.value.as_ref())
                .unwrap_or_else(|| default_message(&constraint))
        });
        e.insert("constraint".into(), constraint.into());
        if let Some(name) = name {
            e.insert("name".into(), name.into());
        }
        e.insert("message".into(), message.into());
        e.insert("shape".into(), r.source_shape.to_string().into());
        found.push((e, nested));
    });
    for (e, nested) in found {
        let before = errors.len();
        if let (Some((value, keys, targets)), true) = (nested, depth < 8) {
            let key = e.get("key").and_then(Value::as_str).unwrap_or_default();
            let inner = format!("{key}.");
            for t in targets {
                if let Some(s) = compiled.shape(&t) {
                    explain(
                        validator,
                        compiled,
                        shapes,
                        &value,
                        s,
                        keys,
                        &inner,
                        depth + 1,
                        lang,
                        errors,
                    );
                }
            }
        }
        // Explained by the object's own errors, or else by this one.
        if errors.len() == before {
            errors.push(Value::Object(e));
        }
    }
}

/// A shape node as a subject.
fn subject(t: &Term) -> Option<NamedOrBlankNodeRef<'_>> {
    match t {
        Term::NamedNode(n) => Some(n.into()),
        Term::BlankNode(b) => Some(b.into()),
        _ => None,
    }
}

/// The key that a result path of one predicate, or of its inverse, is of.
pub(super) fn field_at<'f>(fields: &'f [Field], path: &Path) -> Option<&'f Field> {
    let (predicate, inverse) = match path {
        Path::Predicate(n) => (n, false),
        Path::Inverse(inner) => match inner.as_ref() {
            Path::Predicate(n) => (n, true),
            _ => return None,
        },
        _ => return None,
    };
    fields
        .iter()
        .find(|f| f.predicate.as_ref() == Some(&(predicate.clone(), inverse)))
}

/// A constraint component as the property it is of: `sh:minCount`.
pub(super) fn constraint_name(component: &Term) -> String {
    let component = component.to_string();
    component
        .trim_matches(['<', '>'])
        .strip_prefix(SH)
        .and_then(|c| c.strip_suffix("ConstraintComponent"))
        .map(|c| {
            let mut chars = c.chars();
            let first = chars.next().map(|f| f.to_ascii_lowercase());
            format!(
                "sh:{}{}",
                first.into_iter().collect::<String>(),
                chars.as_str()
            )
        })
        .unwrap_or(component)
}

/// For a constraint that [`super::sentence`] has no words for.
pub(super) fn default_message(constraint: &str) -> String {
    format!("Fails {constraint}")
}

/// The dataset's own shapes of a projected shapes graph, as writes are checked against them
/// (#1196): the generated property shapes are left out, except one that the pack or the own
/// set states (`declared`: a copy refined on the Shapes page, or a customised set). Of such a
/// copy every constraint the set states counts; the value list and counts the readers take
/// from the generated layer (`sh:in`, `sh:minCount`, `sh:maxCount` the set does not state, see
/// `tripletrail::shapes::keep_profile`) do not.
fn own(projected: &Graph, declared: &Graph) -> Graph {
    let property = NamedNode::new_unchecked(format!("{SH}property"));
    let profile =
        ["in", "minCount", "maxCount"].map(|c| NamedNode::new_unchecked(format!("{SH}{c}")));
    let is_generated = |t: NamedOrBlankNodeRef<'_>| matches!(t, NamedOrBlankNodeRef::NamedNode(n) if n.as_str().starts_with(GENERATED));
    let stated = |n: NamedOrBlankNodeRef<'_>| declared.triples_for_subject(n).next().is_some();
    let mut out = Graph::new();
    for t in projected {
        if t.predicate == property.as_ref()
            && let Some(p) = node_ref(t.object)
            && is_generated(p)
            && !stated(p)
        {
            continue;
        }
        if is_generated(t.subject)
            && profile.iter().any(|c| t.predicate == c.as_ref())
            && declared
                .object_for_subject_predicate(t.subject, t.predicate)
                .is_none()
        {
            continue;
        }
        out.insert(t);
    }
    out
}

/// `t` as a node (a property shape is one), if it is.
fn node_ref(t: TermRef<'_>) -> Option<NamedOrBlankNodeRef<'_>> {
    match t {
        TermRef::NamedNode(n) => Some(n.into()),
        TermRef::BlankNode(b) => Some(b.into()),
        _ => None,
    }
}

/// One SPARQL update that removes `removed` (from their graphs) and inserts `added` into
/// `target`; `None` when there is nothing to do.
fn update_text(
    removed: &[(GraphName, Triple)],
    added: &[Triple],
    target: &GraphName,
) -> Option<String> {
    let mut ops: Vec<String> = Vec::new();
    // Blank nodes cannot be in DELETE DATA: a triple with one is matched by a variable,
    // checked to be that blank node's triple by its other terms.
    let mut plain: Vec<(GraphName, String)> = Vec::new();
    for (i, (g, t)) in removed.iter().enumerate() {
        let s = match &t.subject {
            NamedOrBlankNode::BlankNode(_) => format!("?s{i}"),
            s => s.to_string(),
        };
        let o = match &t.object {
            Term::BlankNode(_) => format!("?o{i}"),
            o => o.to_string(),
        };
        let triple = format!("{s} {} {o} .", t.predicate);
        if s.starts_with('?') || o.starts_with('?') {
            let filter = match (&t.subject, &t.object) {
                (NamedOrBlankNode::BlankNode(_), _) => format!("FILTER(isBlank(?s{i}))"),
                _ => format!("FILTER(isBlank(?o{i}))"),
            };
            ops.push(match g {
                // Not DELETE WHERE: it takes no FILTER.
                GraphName::DefaultGraph => {
                    format!("DELETE {{ {triple} }} WHERE {{ {triple} {filter} }}")
                }
                g => format!("DELETE {{ GRAPH {g} {{ {triple} }} }} WHERE {{ GRAPH {g} {{ {triple} {filter} }} }}"),
            });
        } else {
            plain.push((g.clone(), triple));
        }
    }
    let block = |triples: &[(GraphName, String)]| -> String {
        let mut out = String::new();
        let mut graphs: Vec<&GraphName> = triples.iter().map(|(g, _)| g).collect();
        graphs.sort_by_key(|g| g.to_string());
        graphs.dedup();
        for g in graphs {
            let inner: Vec<&str> = triples
                .iter()
                .filter(|(h, _)| h == g)
                .map(|(_, t)| t.as_str())
                .collect();
            match g {
                GraphName::DefaultGraph => out.push_str(&inner.join(" ")),
                g => out.push_str(&format!(" GRAPH {g} {{ {} }}", inner.join(" "))),
            }
            out.push(' ');
        }
        out
    };
    if !plain.is_empty() {
        ops.push(format!("DELETE DATA {{ {}}}", block(&plain)));
    }
    if !added.is_empty() {
        let inserted: Vec<(GraphName, String)> = added
            .iter()
            .map(|t| {
                (
                    target.clone(),
                    format!("{} {} {} .", t.subject, t.predicate, t.object),
                )
            })
            .collect();
        ops.push(format!("INSERT DATA {{ {}}}", block(&inserted)));
    }
    (!ops.is_empty()).then(|| ops.join(" ;\n"))
}
