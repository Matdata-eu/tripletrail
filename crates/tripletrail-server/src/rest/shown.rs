//! What a read of a record shows of its values, and what it does not (#2002): a blank node
//! whose shape nothing states, or one below the embedding depth, is in no record. A write
//! leaves such values alone, and leaves the values that it gives back as they were read.

use super::Field;
use super::write::{Given, given};
use crate::HttpError;
use serde_json::{Map, Number, Value};
use std::collections::{HashMap, HashSet};
use tripletrail::oxigraph::model::vocab::rdf;
use tripletrail::oxigraph::model::{
    BlankNode, GraphName, GraphNameRef, NamedNode, NamedOrBlankNodeRef, Quad, Term, TermRef,
};

/// Whether a record gives the value `t` of `field`.
pub(super) fn shows(field: &Field, t: &Term) -> bool {
    match t {
        _ if field.lang() => matches!(t, Term::Literal(_)),
        Term::BlankNode(_) => field.embed.is_some(),
        t => crate::ogc::value(t).is_some(),
    }
}

/// The data as a record is read from it.
pub(super) struct Reading<'a> {
    pub(super) store: &'a tripletrail::store::Dataset,
    /// The graphs a read has.
    pub(super) readable: &'a dyn Fn(GraphNameRef<'_>) -> bool,
    /// The graph of the kept entailment, which no write changes.
    pub(super) inferred: Option<&'a GraphName>,
}

impl Reading<'_> {
    /// Per value of `given`, the value of `held` it is: the same term, else the one that a
    /// record gives as the same JSON (`"1.50"^^xsd:decimal` is read as `1.5`, and an embedded
    /// object is the blank node it was read from). A blank node is given back only once.
    pub(super) fn matches(
        &self,
        field: &Field,
        held: &[Term],
        given: &[Given<'_>],
    ) -> Result<Vec<Option<usize>>, HttpError> {
        let terms: HashMap<&Term, usize> = held.iter().zip(0..).collect();
        let mut taken: HashSet<usize> = HashSet::new();
        let mut out: Vec<Option<usize>> = given
            .iter()
            .map(|g| terms.get(&g.term).copied().filter(|k| taken.insert(*k)))
            .collect();
        // The others by their JSON, the blank nodes apart: those are compared one by one.
        let mut by_json: HashMap<String, Vec<usize>> = HashMap::new();
        let mut blanks: Vec<(usize, &BlankNode)> = Vec::new();
        for (k, h) in held.iter().enumerate() {
            match h {
                Term::BlankNode(b) => blanks.push((k, b)),
                h => {
                    for read in read_as(field, h) {
                        by_json.entry(read).or_default().push(k);
                    }
                }
            }
        }
        for (i, g) in given.iter().enumerate() {
            if out[i].is_some() {
                continue;
            }
            if let (Term::BlankNode(_), Some(Value::Object(object)), Some(keys)) =
                (&g.term, g.json, &field.embed)
            {
                for (k, b) in &blanks {
                    if !taken.contains(k) && self.same_object(field, keys, b, object)? {
                        out[i] = Some(*k);
                        break;
                    }
                }
            } else {
                let json = match g.json {
                    Some(json) => Some(canonical(json)),
                    None => read_as(field, &g.term).pop(),
                };
                // The first that no other value is, else one that is taken: it is given twice.
                let same = json.and_then(|j| by_json.get(&j));
                let free = same.and_then(|s| s.iter().find(|k| !taken.contains(*k)));
                out[i] = free
                    .or(terms.get(&g.term))
                    .or(same.and_then(|s| s.first()))
                    .copied();
            }
            taken.extend(out[i]);
        }
        Ok(out)
    }

    /// Whether a record gives the blank node `b`, a value of `field`, as `object`.
    fn same_object(
        &self,
        field: &Field,
        keys: &[Field],
        b: &BlankNode,
        object: &Map<String, Value>,
    ) -> Result<bool, HttpError> {
        let mut types: Vec<Term> = self.values(b, &rdf::TYPE.into_owned(), false)?;
        types.retain(|t| matches!(t, Term::NamedNode(_)));
        let same_types = match object.get("type") {
            // Left out, it is the key's class.
            None => match types.as_slice() {
                [] => true,
                [Term::NamedNode(t)] => field.class.as_ref() == Some(t),
                _ => false,
            },
            Some(given) => {
                let given: Vec<&str> = match given {
                    Value::Array(given) => given.iter().filter_map(Value::as_str).collect(),
                    one => one.as_str().into_iter().collect(),
                };
                let is = |t: &Term, g: &str| matches!(t, Term::NamedNode(n) if n.as_str() == g);
                types.iter().all(|t| given.iter().any(|g| is(t, g)))
                    && given.iter().all(|g| types.iter().any(|t| is(t, g)))
            }
        };
        if !same_types {
            return Ok(false);
        }
        for key in keys {
            let Some((predicate, inverse)) = &key.predicate else {
                continue;
            };
            let mut held = self.values(b, predicate, *inverse)?;
            held.retain(|t| shows(key, t));
            let Ok(given) = given(key, object.get(&key.key).unwrap_or(&Value::Null)) else {
                return Ok(false);
            };
            let matched = self.matches(key, &held, &given)?;
            let kept: HashSet<usize> = matched.iter().flatten().copied().collect();
            if matched.contains(&None) || kept.len() != held.len() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether the blank node `b`, embedded with `keys`, has anything a record does not give,
    /// itself or in the objects below it.
    pub(super) fn hides(&self, b: &BlankNode, keys: &[Field]) -> Result<bool, HttpError> {
        for q in self.quads(Some(b.as_ref().into()), None, None)? {
            if self.inferred == Some(&q.graph_name)
                || (q.predicate.as_ref() == rdf::TYPE && matches!(q.object, Term::NamedNode(_)))
            {
                continue;
            }
            let key = keys.iter().find(|k| {
                k.predicate
                    .as_ref()
                    .is_some_and(|(p, inverse)| *p == q.predicate && !inverse)
                    && shows(k, &q.object)
            });
            let hidden = match (key, &q.object) {
                (None, _) => true,
                (Some(key), Term::BlankNode(below)) => match &key.embed {
                    Some(keys) => self.hides(below, keys)?,
                    None => true,
                },
                _ => false,
            };
            if hidden {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The values of a property of `b`, or of its inverse, each once.
    fn values(
        &self,
        b: &BlankNode,
        predicate: &NamedNode,
        inverse: bool,
    ) -> Result<Vec<Term>, HttpError> {
        let quads = if inverse {
            self.quads(None, Some(predicate), Some(b.as_ref().into()))?
        } else {
            self.quads(Some(b.as_ref().into()), Some(predicate), None)?
        };
        let mut out: Vec<Term> = Vec::new();
        for q in quads {
            let value = if inverse { q.subject.into() } else { q.object };
            if !out.contains(&value) {
                out.push(value);
            }
        }
        Ok(out)
    }

    fn quads(
        &self,
        s: Option<NamedOrBlankNodeRef<'_>>,
        p: Option<&NamedNode>,
        o: Option<TermRef<'_>>,
    ) -> Result<Vec<Quad>, HttpError> {
        let mut out = Vec::new();
        for q in self
            .store
            .quads_for_pattern(s, p.map(NamedNode::as_ref), o, None)
        {
            let q = q.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
            if (self.readable)(q.graph_name.as_ref()) {
                out.push(q);
            }
        }
        Ok(out)
    }
}

/// What a record gives for a value that is no blank node, to compare: its JSON, or its text and
/// language. For a number that a double cannot hold also the nearest double, as which most
/// clients read it and send it back.
fn read_as(field: &Field, t: &Term) -> Vec<String> {
    let v = match t {
        Term::Literal(l) if field.lang() => {
            return vec![format!(
                "{}@{}",
                l.language().unwrap_or_default(),
                l.value()
            )];
        }
        _ if field.lang() => None,
        t => crate::ogc::value(t),
    };
    let mut out: Vec<String> = v.iter().map(canonical).collect();
    if let Some(Value::Number(n)) = v
        && let Some(double) = n.as_f64().and_then(Number::from_f64)
    {
        let double = canonical(&Value::Number(double));
        if !out.contains(&double) {
            out.push(double);
        }
    }
    out
}

/// A JSON value to compare: `400.0` and `400` are the same, as clients write one for the other.
fn canonical(v: &Value) -> String {
    match v {
        Value::Number(n) => crate::json_number::plain(n.as_str()).unwrap_or_else(|| n.to_string()),
        v => v.to_string(),
    }
}
