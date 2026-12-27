//! Refusing the writes that break a dataset's shapes (#1660, decision record 0022): the
//! dataset's setting `onViolation`, where its shapes come from, and what a refused SPARQL
//! Update, Graph Store request or RDF Patch answers.

use crate::admin::Entry;
use crate::shapes::{self, OnViolation};
use crate::{Context, HttpError, Params, Reply, Request, State, accepted, json_reply};
use serde_json::{Map, Value, json};
use std::sync::Mutex;
use tripletrail::geo::sync::LockUnpoisoned;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::{GraphNameRef, Term};
use tripletrail::shacl::Slow;
use tripletrail::{AddedViolations, ReadableGraphs, SeenViolation, WriteRefused};

/// One change of the setting at a time, so that what is kept and what is checked agree.
static CHANGES: Mutex<()> = Mutex::new(());

/// Checks the writes of a dataset that is about to be served, when it is set to refuse them.
/// Its shapes are compiled at the first write: when they no longer compile, writes are refused
/// until they do.
pub(crate) fn follow(state: &State, entry: &Entry) {
    if of(state, entry) == OnViolation::Refuse
        && let Err(e) = entry
            .engine
            .check_writes_from_now(shapes::write_shapes(state, entry))
    {
        eprintln!(
            "{}: writes that break its shapes are not refused: {e}",
            entry.name
        );
    }
}

/// The dataset's setting.
pub(crate) fn of(state: &State, entry: &Entry) -> OnViolation {
    shapes::folder_of(state, entry).map_or(OnViolation::Flag, |f| shapes::on_violation(&f))
}

/// `POST /$/datasets/{name}/on-violation`: refuses (`onViolation=refuse`) the writes that add a
/// violation of the dataset's shapes, or lets them pass (`flag`, the default). The data is not
/// validated. Answers the shapes that make writes slow, with why.
pub(crate) fn set(state: &State, entry: &Entry, params: &Params) -> Result<Reply, HttpError> {
    let setting = match params.get("onViolation") {
        Some("refuse") => OnViolation::Refuse,
        Some("flag") => OnViolation::Flag,
        Some(other) => {
            return Err(HttpError::bad_request(format!(
                "onViolation must be refuse or flag, not {other}"
            )));
        }
        None => {
            return Err(HttpError::bad_request(
                "onViolation=refuse or flag is required",
            ));
        }
    };
    let folder = shapes::folder_of(state, entry).ok_or_else(|| {
        HttpError(
            409,
            format!(
                "Dataset {} is in memory and the server has no --location to keep the setting in",
                entry.name
            ),
        )
    })?;
    let _change = CHANGES.lock_unpoisoned();
    let engine = &entry.engine;
    let mut answer = json!({ "dataset": entry.name, "onViolation": setting.name() });
    if setting == OnViolation::Refuse {
        let slow = engine
            .check_writes_with(shapes::write_shapes(state, entry))
            .map_err(|e| {
                HttpError(
                    409,
                    format!("Writes to {} can't be checked: {e}", entry.name),
                )
            })?;
        answer["slowShapes"] = slow
            .iter()
            .map(|(shape, why)| {
                json!({
                    "shape": shape.as_str(),
                    "reason": match why {
                        Slow::Sparql => "sparql",
                        Slow::Rules => "rules",
                    },
                })
            })
            .collect();
    }
    let kept = shapes::set_on_violation(&folder, setting)
        .map_err(|e| HttpError(500, format!("Keeping onViolation: {e}")));
    if kept.is_err() {
        // As it is kept: what a restart would do.
        if of(state, entry) == OnViolation::Flag && engine.checks_writes() {
            engine.check_writes(None)?;
        }
        kept?;
    }
    if setting == OnViolation::Flag && engine.checks_writes() {
        engine.check_writes(None)?;
    }
    Ok(json_reply(200, &answer))
}

/// The status and the message of a write that the check of the shapes refused, for every
/// write path; `None` for another error. The message names no node of the data, which the
/// caller may not read.
pub(crate) fn status(e: &tripletrail::Error) -> Option<HttpError> {
    use tripletrail::store::{DatasetError, StoreError};
    if let Some(refused) = not_entailed(e) {
        return Some(refused);
    }
    let status = match e.write_refused() {
        Some(WriteRefused::Cancelled) => 503,
        // The check needed more than the query memory: no fault of the write or the shapes.
        Some(WriteRefused::Failed(why)) if why.contains("more memory than its limit") => 503,
        Some(_) => 422,
        None if matches!(
            e,
            tripletrail::Error::Dataset(DatasetError::Store(StoreError::LoadNotChecked(_)))
        ) =>
        {
            return Some(too_large());
        }
        None => return None,
    };
    let message = e.to_string();
    let mut letters = message.chars();
    let message = letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    });
    Some(HttpError(status, message))
}

/// A write that a kept entailment did not follow: `503` when it took too long, `422` when too
/// many triples follow from it.
fn not_entailed(e: &tripletrail::Error) -> Option<HttpError> {
    use tripletrail::store::{DatasetError, StoreError, UpdateError};
    let tripletrail::Error::Dataset(
        DatasetError::Store(e) | DatasetError::StoreUpdate(UpdateError::Store(e)),
    ) = e
    else {
        return None;
    };
    match e {
        StoreError::EntailmentStopped => Some(HttpError(
            503,
            "The timeout ran out while the dataset's entailment was brought up to date with \
             this write. Nothing was written"
                .to_owned(),
        )),
        StoreError::EntailmentTooLarge(most) => Some(HttpError(
            422,
            format!(
                "More than {most} triples would be inferred with this write. Nothing was written. \
                 A long chain of classes, or of a transitive property, gives a number of triples \
                 that grows with the square of its length"
            ),
        )),
        _ => None,
    }
}

/// A load past what is checked in one request: `413`, with the two ways to load it.
pub(crate) fn too_large() -> HttpError {
    HttpError(
        413,
        format!(
            "This dataset refuses writes that break its shapes, and a load of more than {} \
             triples can't be checked. Nothing was written. Load it into a new dataset, validate \
             that and swap the alias; or set onViolation=flag, load, validate, and set \
             onViolation=refuse again",
            tripletrail::store::Store::LARGEST_CHECKED_LOAD
        ),
    )
}

/// How to answer a request whose write is refused: what its caller may read, and in which
/// format.
#[derive(Default)]
pub(crate) struct Refusal {
    /// RDF, when the client asks for it before any JSON; else `application/problem+json`.
    format: Option<RdfFormat>,
    /// `None` for a caller who reads the whole dataset.
    partly: Option<Partly>,
    /// The languages of the request, for the message to show.
    languages: Option<String>,
}

/// What a caller reads of a dataset who does not read all of it.
struct Partly {
    /// The graphs they read whole; `None`: none that can be told.
    graphs: Option<ReadableGraphs>,
}

impl Refusal {
    pub(crate) fn of(request: &Request, context: &Context) -> Self {
        Self {
            format: accepted(request)
                .iter()
                .map_while(|t| match t.as_str() {
                    // `text/plain`: what YASGUI and other editors send with an update, not a
                    // wish for N-Triples (#1662).
                    "application/json"
                    | "application/problem+json"
                    | "application/*"
                    | "text/plain"
                    | "text/*"
                    | "*/*" => None,
                    t => Some(RdfFormat::from_media_type(t)),
                })
                .flatten()
                .next(),
            languages: crate::languages(request),
            ..Self::rdf4j(context)
        }
    }

    /// For what `view` shows, where the answer has one format.
    pub(crate) fn seen_in(view: &crate::View) -> Self {
        Self {
            format: None,
            partly: (view.graphs.is_some() || view.rows.is_some()).then(|| Partly {
                graphs: view.graphs.clone().filter(|_| view.rows.is_none()),
            }),
            languages: None,
        }
    }

    /// For [`Self::answer_rdf4j`], which has one format.
    pub(crate) fn rdf4j(context: &Context) -> Self {
        Self {
            format: None,
            partly: (!context.reads_all()).then(|| Partly {
                graphs: context
                    .readable
                    .clone()
                    .filter(|_| context.row_rules.is_none()),
            }),
            languages: None,
        }
    }

    /// The violations as far as the caller may read them.
    pub(crate) fn seen<'a>(&self, found: &'a AddedViolations) -> Vec<SeenViolation<'a>> {
        match &self.partly {
            None => found.all(),
            Some(partly) => {
                let graphs = partly.graphs.as_ref();
                found.seen_by(&|g: GraphNameRef<'_>| graphs.is_some_and(|r| r.contains(g)))
            }
        }
    }

    /// The answer to a write that failed with `e`: the violations it would have added, or the
    /// error.
    pub(crate) fn answer(&self, e: tripletrail::Error) -> Result<Reply, HttpError> {
        let Some(WriteRefused::Violations(found)) = e.write_refused() else {
            return Err(e.into());
        };
        let seen = self.seen(found);
        let mut reply = match self.format {
            Some(format) => {
                let mut triples = Vec::new();
                found.report(&seen, &mut |t| triples.push(t));
                let mut reply = crate::reason::rdf_reply(format, &triples)?;
                reply.status = 422;
                reply
            }
            None => {
                let languages = self.languages.as_deref().unwrap_or("en");
                problem(found, seen.iter().map(|v| error(v, languages)).collect())
            }
        };
        reply.headers.push(("Vary", "Accept".to_owned()));
        Ok(reply)
    }

    /// The same for an RDF4J client (#1661): `409` with the report as RDF4J's own SHACL store
    /// sends it, whatever `Accept` says, which its Java client raises as a
    /// `ValidationException`. It takes the text for ISO 8859-1 when no charset is named.
    pub(crate) fn answer_rdf4j(&self, e: tripletrail::Error) -> Result<Reply, HttpError> {
        let Some(WriteRefused::Violations(found)) = e.write_refused() else {
            return Err(e.into());
        };
        let mut triples = Vec::new();
        found.report(&self.seen(found), &mut |t| triples.push(t));
        let mut reply = crate::reason::rdf_reply(RdfFormat::NQuads, &triples)?;
        reply.status = 409;
        reply.content_type = Some(RDF4J_REPORT.to_owned());
        Ok(reply)
    }
}

/// What RDF4J's client knows a validation report by.
const RDF4J_REPORT: &str = "application/shacl-validation-report+n-quads; charset=utf-8";

/// `application/problem+json` (RFC 9457), with the violations listed as `errors`.
pub(crate) fn problem(found: &AddedViolations, errors: Vec<Value>) -> Reply {
    let body = json!({
        "type": "about:blank",
        "title": "The write breaks the shapes of the dataset",
        "status": 422,
        "detail": format!("Nothing was written: {found}"),
        "resultCount": found.count,
        "truncated": found.count > errors.len(),
        "errors": errors,
    });
    Reply::bytes(
        422,
        "application/problem+json",
        body.to_string().into_bytes(),
    )
}

/// The shape's message in the first of `languages` that it has (#2007).
pub(crate) fn message<'a>(v: &SeenViolation<'a>, languages: &str) -> Option<&'a str> {
    let messages = v.messages.iter().filter_map(|m| match m {
        Term::Literal(l) => {
            let rank = crate::tiles::label_rank(l.language(), languages);
            Some((rank, l.language(), l.value()))
        }
        _ => None,
    });
    messages.min().map(|(_, _, text)| text)
}

/// One violation, named as `/validate` names them. A node or value that the caller may not read is left out.
fn error(v: &SeenViolation<'_>, languages: &str) -> Value {
    use crate::profile::term;
    let mut out = Map::new();
    let nodes = [
        ("focusNode", v.focus_node),
        ("judgedNode", v.judged_node),
        ("value", v.value),
    ];
    for (name, node) in nodes {
        if let Some(node) = node {
            out.insert(name.to_owned(), term(node));
        }
    }
    if let Some(path) = v.path() {
        out.insert("resultPath".to_owned(), path.into());
    }
    out.insert("shapeIri".to_owned(), v.shape().as_str().into());
    out.insert("sourceConstraintComponent".to_owned(), term(v.component()));
    if let Some(message) = message(v, languages) {
        out.insert("message".to_owned(), message.into());
    }
    out.insert(
        "messages".to_owned(),
        v.messages
            .iter()
            .map(|m| match m {
                Term::Literal(l) => l.value().to_owned(),
                other => other.to_string(),
            })
            .collect(),
    );
    Value::Object(out)
}
