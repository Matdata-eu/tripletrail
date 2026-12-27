//! A write of records that the check of the shapes refuses (#625, decision record 0022): its
//! violations as the errors that these writes answer with, by key where they are of the record.

use super::write::{Plan, constraint_name, default_message, field_at};
use super::{ApiSet, sentence};
use crate::{HttpError, Reply, View, on_violation};
use serde_json::{Map, Value, json};
use tripletrail::oxigraph::model::Term;
use tripletrail::{AddedViolations, Error, SeenViolation, WriteRefused};

/// The violations that writes would have added.
pub(crate) struct Refusal {
    found: AddedViolations,
    /// Each with the write it is about, by its place, when that can be told.
    errors: Vec<(Option<usize>, Value)>,
}

/// What the write of `writes` came to: refused for the shapes, as far as the caller may see
/// it in `view`; `None` when it was made.
pub(super) fn outcome(
    result: Result<(), Error>,
    writes: &[(&ApiSet, &Plan)],
    view: &View,
) -> Result<Option<Refusal>, HttpError> {
    let Err(e) = result else { return Ok(None) };
    let Some(WriteRefused::Violations(found)) = e.write_refused() else {
        return Err(e.into());
    };
    let errors = on_violation::Refusal::seen_in(view)
        .seen(found)
        .iter()
        .map(|v| error(v, writes, view.language()))
        .collect();
    Ok(Some(Refusal {
        found: found.clone(),
        errors,
    }))
}

impl Refusal {
    /// Why nothing was written, in a sentence.
    pub(super) fn detail(&self) -> String {
        format!("Nothing was written: {}", self.found)
    }

    /// `422` with every violation, for a write of one record.
    pub(super) fn reply(self) -> Reply {
        on_violation::problem(&self.found, self.all())
    }

    /// Every error.
    pub(super) fn all(&self) -> Vec<Value> {
        self.errors.iter().map(|(_, e)| e.clone()).collect()
    }

    /// The errors of the write at `place`, or those of none (`None`).
    pub(super) fn of(&self, place: Option<usize>) -> Vec<Value> {
        let of = self.errors.iter().filter(|(i, _)| *i == place);
        of.map(|(_, e)| e.clone()).collect()
    }

    /// How many violations there are, also those not listed.
    pub(super) fn count(&self) -> usize {
        self.found.count
    }
}

/// One violation, with the write it is about.
fn error(v: &SeenViolation<'_>, writes: &[(&ApiSet, &Plan)], lang: &str) -> (Option<usize>, Value) {
    let mut e = Map::new();
    // The record written, or a blank node embedded in it: by key.
    let own = v.focus_node.and_then(|focus| {
        writes.iter().enumerate().find_map(|(i, (set, plan))| {
            let (prefix, fields) = plan.place_of(focus, &set.fields)?;
            Some((i, prefix, fields))
        })
    });
    let field = own
        .as_ref()
        .and_then(|(_, prefix, fields)| Some((prefix, field_at(fields, v.result_path()?)?)));
    if let Some((prefix, field)) = field {
        e.insert("key".into(), format!("{prefix}{}", field.key).into());
    } else if let Some(path) = v.path() {
        e.insert("resultPath".into(), path.into());
    }
    // A blank node has no name worth giving.
    for (name, node) in [("focusNode", v.focus_node), ("judgedNode", v.judged_node)] {
        if let Some(Term::NamedNode(n)) = node {
            e.insert(name.into(), n.as_str().into());
        }
    }
    if let Some(value) = v.value.filter(|v| !v.is_blank_node()) {
        let json = crate::ogc::value(value).unwrap_or_else(|| value.to_string().into());
        e.insert("value".into(), json);
    }
    let constraint = constraint_name(v.component());
    let field = field.map(|(_, field)| field);
    let name = sentence::name(field, None, v.result_path(), lang);
    let message = on_violation::message(v, lang).map_or_else(
        || {
            let asks = field.map_or(&[][..], |f| f.asks.as_slice());
            sentence::sentence(&constraint, asks, name.as_deref(), v.value)
                .unwrap_or_else(|| default_message(&constraint))
        },
        ToOwned::to_owned,
    );
    e.insert("constraint".into(), constraint.into());
    if let Some(name) = name {
        e.insert("name".into(), name.into());
    }
    e.insert("message".into(), message.into());
    e.insert("shape".into(), v.shape().to_string().into());
    // Else the write that names the resource, as one that uses what another record has.
    let named = || {
        let nodes = [v.judged_node, v.focus_node, v.value];
        nodes.into_iter().flatten().find_map(|t| {
            let first = writes.iter().position(|(_, plan)| plan.named_term(t));
            first.or_else(|| writes.iter().position(|(_, plan)| plan.names(t)))
        })
    };
    (own.map(|(i, ..)| i).or_else(named), Value::Object(e))
}

/// Adds to a dry run's answer that the write would be refused.
pub(super) fn told(answer: &mut Value, errors: Vec<Value>) {
    answer["refused"] = json!(true);
    if !errors.is_empty() {
        answer["errors"] = errors.into();
    }
}
