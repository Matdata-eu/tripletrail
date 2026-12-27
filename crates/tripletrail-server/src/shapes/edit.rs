//! The shapes editor's routes (#145): `GET …/shapes/outline`, every node shape of the layers
//! with its property shapes and their reader settings, and `POST …/shapes/edit`, which
//! changes those settings, and the SHACL Core constraints (#1136, see [`super::constraints`]),
//! in the dataset's own set, as its next version.

use super::constraints::{self, Form, On};
use super::{
    Active, Binding, SetFile, WRITES, active, current, invalid, own_files, versions, write_version,
};
use crate::admin::Entry;
use crate::{HttpError, Params, State, View};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
use tripletrail::oxigraph::model::vocab::{rdf, rdfs, xsd};
use tripletrail::oxigraph::model::{
    Graph, Literal, NamedNode, NamedNodeRef, NamedOrBlankNode, NamedOrBlankNodeRef, Term, TermRef,
    Triple,
};
use tripletrail::shapes::{self, common_datatype, datatypes_of};

const SH: &str = "http://www.w3.org/ns/shacl#";

pub(super) fn sh(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{SH}{local}"))
}
pub(super) fn tts(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{}{local}", shapes::TTS))
}

/// A setting the editor changes: its name in the API, its predicate, and its kind.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Number,
    Flag,
    Iri,
    /// Readers, by name (`map`, `describe`…), as their `tts:Reader-…` concepts.
    Readers,
    /// A list of IRIs.
    Iris,
    /// `true` or `false`, both written: for a setting whose default is `true` (#1098).
    Bool,
    /// The IRI of one of the shape's property paths (#1168).
    Path,
    /// `tts:colorClasses`: `[{"upTo", "label"?}]`, low to high, the last without `upTo`
    /// (#1168).
    Classes,
    /// `tts:validity`: `{"path"}` (a property path of the shape) or `{"start", "end"}` (either
    /// may be left out), as a predicate or a node with `tts:start` and `tts:end` (#1168).
    Validity,
}

const SETTINGS: [(&str, &str, Kind); 25] = [
    ("name", "http://www.w3.org/ns/shacl#name", Kind::Text),
    (
        "description",
        "http://www.w3.org/ns/shacl#description",
        Kind::Text,
    ),
    ("order", "http://www.w3.org/ns/shacl#order", Kind::Number),
    ("group", "http://www.w3.org/ns/shacl#group", Kind::Iri),
    ("hidden", "http://datashapes.org/dash#hidden", Kind::Flag),
    (
        "hiddenFrom",
        "http://w3id.org/tripletrail/shapes#hiddenFrom",
        Kind::Readers,
    ),
    (
        "onlyFor",
        "http://w3id.org/tripletrail/shapes#onlyFor",
        Kind::Readers,
    ),
    (
        "deactivated",
        "http://www.w3.org/ns/shacl#deactivated",
        Kind::Flag,
    ),
    ("viewer", "http://datashapes.org/dash#viewer", Kind::Iri),
    ("key", "http://w3id.org/tripletrail/shapes#key", Kind::Text),
    (
        "label",
        "http://www.w3.org/2000/01/rdf-schema#label",
        Kind::Text,
    ),
    (
        "profiles",
        "http://w3id.org/tripletrail/shapes#inProfile",
        Kind::Iris,
    ),
    (
        "color",
        "http://w3id.org/tripletrail/shapes#color",
        Kind::Text,
    ),
    (
        "minZoom",
        "http://w3id.org/tripletrail/shapes#minZoom",
        Kind::Number,
    ),
    (
        "drawOrder",
        "http://w3id.org/tripletrail/shapes#drawOrder",
        Kind::Number,
    ),
    (
        "facet",
        "http://w3id.org/tripletrail/shapes#facet",
        Kind::Iri,
    ),
    ("time", "http://w3id.org/tripletrail/shapes#time", Kind::Iri),
    // #1098: node shapes'
    (
        "iriTemplate",
        "http://w3id.org/tripletrail/shapes#iriTemplate",
        Kind::Text,
    ),
    (
        "searchable",
        "http://w3id.org/tripletrail/shapes#searchable",
        Kind::Bool,
    ),
    (
        "mergeBelow",
        "http://w3id.org/tripletrail/shapes#mergeBelow",
        Kind::Number,
    ),
    (
        "labelPath",
        "http://w3id.org/tripletrail/shapes#labelPath",
        Kind::Path,
    ),
    (
        "validity",
        "http://w3id.org/tripletrail/shapes#validity",
        Kind::Validity,
    ),
    // and property shapes'.
    (
        "colorBy",
        "http://w3id.org/tripletrail/shapes#colorBy",
        Kind::Number,
    ),
    (
        "orderedPeriod",
        "http://w3id.org/tripletrail/shapes#orderedPeriod",
        Kind::Flag,
    ),
    (
        "colorClasses",
        "http://w3id.org/tripletrail/shapes#colorClasses",
        Kind::Classes,
    ),
];

/// The editor shapes of the forms.
const EDITOR_SHAPES: &str = include_str!("editor.ttl");

/// `GET …/shapes/form`: the fields of the forms for a node shape (`node`) and a property shape
/// (`property`), read from the editor shapes (`editor.ttl`): each with its `setting` (of the
/// edit API), `label`, `description`, `editor` (the local name of its `dash:editor`),
/// `multiple` (no `sh:maxCount 1`), `datatype`, `pattern`, `min` and `max`, and the values to
/// choose from: `in` (`{value, label}`, from `sh:in`, or the readers for `sh:class tts:Reader`)
/// or `class` (the IRI of the class whose instances are offered, for `dash:InstancesSelectEditor`).
pub(crate) fn form() -> Result<Value, HttpError> {
    let g = parse(EDITOR_SHAPES).map_err(|e| HttpError(500, format!("editor.ttl: {e}")))?;
    let vocabulary = parse(shapes::VOCABULARY).unwrap_or_default();
    let dash = |l: &str| NamedNode::new_unchecked(format!("http://datashapes.org/dash#{l}"));
    let text = |g: &Graph, s: NamedOrBlankNodeRef<'_>, p: &NamedNode| match g
        .object_for_subject_predicate(s, p)
    {
        Some(TermRef::Literal(l)) => Some(l.value().to_owned()),
        _ => None,
    };
    let local = |iri: &str| iri.rsplit(['#', '/', ':']).next().unwrap_or(iri).to_owned();
    let mut out = Map::new();
    // The reader settings' forms, then the constraints' (#1136).
    for (key, form) in [
        ("node", "NodeShapeForm"),
        ("property", "PropertyShapeForm"),
        ("nodeConstraints", "NodeConstraintsForm"),
        ("propertyConstraints", "PropertyConstraintsForm"),
    ] {
        let shape = NamedNode::new_unchecked(format!("urn:tripletrail:editor:{form}"));
        let mut fields: Vec<(f64, Value)> = Vec::new();
        for f in g
            .objects_for_subject_predicate(&shape, &sh("property"))
            .filter_map(node_of)
        {
            let Some(TermRef::NamedNode(path)) = g.object_for_subject_predicate(&f, &sh("path"))
            else {
                continue;
            };
            let constraint = key.ends_with("Constraints");
            let form_of = constraints::by_predicate(path.as_str()).map(|(_, f)| f.name());
            let Some((name, kind)) = (if constraint {
                constraints::by_predicate(path.as_str()).map(|(n, _)| (n, Kind::Iri))
            } else {
                SETTINGS
                    .iter()
                    .find(|(_, p, _)| *p == path.as_str())
                    .map(|(n, _, k)| (*n, *k))
            }) else {
                return Err(HttpError(
                    500,
                    format!(
                        "editor.ttl: {} is no {} of the editor",
                        path.as_str(),
                        if constraint { "constraint" } else { "setting" }
                    ),
                ));
            };
            let order = text(&g, f.as_ref(), &sh("order"))
                .and_then(|o| o.parse::<f64>().ok())
                .unwrap_or(f64::MAX);
            let mut v = Map::new();
            v.insert(
                (if constraint { "constraint" } else { "setting" }).into(),
                json!(name),
            );
            if constraint {
                // How the page edits its value: `iri`, `count`, `terms`… (constraints.rs).
                v.insert("form".into(), json!(form_of));
            }
            v.insert("label".into(), json!(text(&g, f.as_ref(), &sh("name"))));
            if let Some(d) = text(&g, f.as_ref(), &sh("description")) {
                v.insert("description".into(), json!(d));
            }
            if let Some(TermRef::NamedNode(e)) = g.object_for_subject_predicate(&f, &dash("editor"))
            {
                v.insert("editor".into(), json!(local(e.as_str())));
            }
            v.insert(
                "multiple".into(),
                json!(text(&g, f.as_ref(), &sh("maxCount")).as_deref() != Some("1")),
            );
            if let Some(TermRef::NamedNode(d)) = g.object_for_subject_predicate(&f, &sh("datatype"))
            {
                v.insert("datatype".into(), json!(local(d.as_str())));
            }
            if let Some(p) = text(&g, f.as_ref(), &sh("pattern")) {
                v.insert("pattern".into(), json!(p));
            }
            for (k, p) in [("min", "minInclusive"), ("max", "maxInclusive")] {
                if let Some(n) = text(&g, f.as_ref(), &sh(p)).and_then(|n| n.parse::<f64>().ok()) {
                    v.insert(k.into(), json!(n));
                }
            }
            // A value's label: from the editor shapes (the datatypes), else the vocabulary.
            let label_of = |iri: NamedNodeRef<'_>| -> String {
                [&g, &vocabulary]
                    .into_iter()
                    .find_map(|graph| {
                        [
                            NamedNode::new_unchecked(rdfs::LABEL.as_str()),
                            skos("prefLabel"),
                        ]
                        .iter()
                        .find_map(|p| {
                            match graph.object_for_subject_predicate(iri, p) {
                                Some(TermRef::Literal(l)) => Some(l.value().to_owned()),
                                _ => None,
                            }
                        })
                    })
                    .unwrap_or_else(|| local(iri.as_str()))
            };
            let comment = NamedNode::new_unchecked(rdfs::COMMENT.as_str());
            if kind == Kind::Readers {
                let readers: Vec<Value> = shapes::Reader::ALL
                    .iter()
                    .map(|r| json!({ "value": r.name(), "label": label_of(r.iri().as_ref()) }))
                    .collect();
                v.insert("in".into(), json!(readers));
            } else if let Some(list) = g.object_for_subject_predicate(&f, &sh("in")) {
                let mut values = Vec::new();
                let mut at = list.into_owned();
                while let Some(item) = subject_of_term(&at)
                    .and_then(|n| g.object_for_subject_predicate(&n, rdf::FIRST))
                {
                    if let TermRef::NamedNode(i) = item {
                        let mut o = json!({ "value": i.as_str(), "label": label_of(i) });
                        if let Some(d) = text(&g, i.into(), &comment) {
                            o["description"] = json!(d);
                        }
                        values.push(o);
                    }
                    match subject_of_term(&at)
                        .and_then(|n| g.object_for_subject_predicate(&n, rdf::REST))
                    {
                        Some(next) => at = next.into_owned(),
                        None => break,
                    }
                }
                v.insert("in".into(), json!(values));
            } else if let Some(TermRef::NamedNode(c)) =
                g.object_for_subject_predicate(&f, &sh("class"))
            {
                v.insert("class".into(), json!(c.as_str()));
            }
            fields.push((order, Value::Object(v)));
        }
        fields.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.insert(
            key.into(),
            json!(fields.into_iter().map(|(_, v)| v).collect::<Vec<_>>()),
        );
    }
    Ok(Value::Object(out))
}

fn subject_of_term(t: &Term) -> Option<NamedOrBlankNode> {
    match t {
        Term::NamedNode(n) => Some(n.clone().into()),
        Term::BlankNode(b) => Some(b.clone().into()),
        _ => None,
    }
}

fn setting(name: &str) -> Result<(NamedNode, Kind), HttpError> {
    SETTINGS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, p, k)| (NamedNode::new_unchecked(*p), *k))
        .ok_or_else(|| {
            HttpError::bad_request(format!(
                "Unknown setting {name}: the settings are {}",
                SETTINGS.map(|(n, _, _)| n).join(", ")
            ))
        })
}

/// Most colour classes a map draws (the tiles' `RANGE_CLASSES`).
const MOST_CLASSES: usize = 8;

/// `tts:colorClasses` as the edit API takes it: `[{"upTo", "label"}]`.
fn classes_json(graph: &Graph, head: TermRef<'_>) -> Value {
    json!(
        constraints::members(graph, head)
            .into_iter()
            .map(|k| match k {
                TermRef::BlankNode(b) => {
                    let at = |p: NamedNodeRef<'_>| graph.object_for_subject_predicate(b, p);
                    json!({
                        "upTo": at(tts("upTo").as_ref()).map_or(Value::Null, term_json),
                        "label": at(rdfs::LABEL).map_or(Value::Null, term_json),
                    })
                }
                _ => Value::Null,
            })
            .collect::<Vec<_>>()
    )
}

/// The objects and triples of a `tts:colorClasses` change (#1168): 2 to [`MOST_CLASSES`]
/// classes, each with a number above the last one's as `upTo` but the last, which has none,
/// and an optional label; an RDF list of nodes.
fn color_classes(value: &Value) -> Result<(Vec<Term>, Vec<Triple>), HttpError> {
    let bad = |m: String| HttpError::bad_request(format!("edit: colorClasses {m}"));
    let list = match value {
        Value::Null => return Ok((Vec::new(), Vec::new())),
        Value::Array(l) if l.is_empty() => return Ok((Vec::new(), Vec::new())),
        Value::Array(l) => l,
        v => return Err(bad(format!("is a list of {{upTo, label}}, not {v}"))),
    };
    if list.len() < 2 || list.len() > MOST_CLASSES {
        return Err(bad(format!(
            "has 2 to {MOST_CLASSES} classes, not {}",
            list.len()
        )));
    }
    let mut members = Vec::new();
    let mut triples = Vec::new();
    let mut below: Option<f64> = None;
    for (i, k) in list.iter().enumerate() {
        let last = i + 1 == list.len();
        let up_to = match &k["upTo"] {
            Value::Null if last => None,
            Value::String(s) if s.is_empty() && last => None,
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        let node = tripletrail::oxigraph::model::BlankNode::default();
        match up_to {
            Some(u) if last => {
                return Err(bad(format!(
                    "class {}: the last class takes every higher value, so it has no upTo, not {u}",
                    i + 1
                )));
            }
            Some(u) if !u.is_finite() || below.is_some_and(|b| u <= b) => {
                return Err(bad(format!(
                    "class {}: upTo {u} is not above the class before",
                    i + 1
                )));
            }
            Some(u) => {
                below = Some(u);
                triples.push(Triple::new(
                    node.clone(),
                    tts("upTo"),
                    Literal::new_typed_literal(format!("{u}"), xsd::DECIMAL),
                ));
            }
            None if !last => {
                return Err(bad(format!("class {}: upTo is a number", i + 1)));
            }
            None => {}
        }
        if let Some(label) = k["label"].as_str().filter(|l| !l.trim().is_empty()) {
            triples.push(Triple::new(
                node.clone(),
                rdfs::LABEL,
                Literal::new_simple_literal(label),
            ));
        }
        members.push(Term::from(node));
    }
    let (head, cells) = constraints::list(members);
    triples.extend(cells);
    Ok((vec![head], triples))
}

/// The settings of the dataset's own set as a whole (#1168), not of a shape: the edit API's
/// name, predicate and kind.
const SET_SETTINGS: [(&str, &str, Kind); 4] = [
    (
        "labelStrip",
        "http://w3id.org/tripletrail/shapes#labelStrip",
        Kind::Text,
    ),
    (
        "mostSpecificOnly",
        "http://w3id.org/tripletrail/shapes#mostSpecificOnly",
        Kind::Flag,
    ),
    (
        "hidesGenerated",
        "http://w3id.org/tripletrail/shapes#hidesGenerated",
        Kind::Readers,
    ),
    (
        "qualityReport",
        "http://w3id.org/tripletrail/shapes#qualityReport",
        Kind::Iris,
    ),
];

/// The own set's settings as the outline gives them: `labelStrip` (the patterns), whether
/// `mostSpecificOnly`, `hidesGenerated` (reader names) and `qualityReport` (graph IRIs).
fn set_settings_of(own: Option<&Graph>) -> Value {
    let mut out = Map::new();
    let Some(g) = own else {
        return Value::Object(out);
    };
    for (name, p, kind) in SET_SETTINGS {
        let values: Vec<TermRef<'_>> = g
            .triples_for_predicate(&NamedNode::new_unchecked(p))
            .map(|t| t.object)
            .collect();
        let v = match kind {
            Kind::Flag => json!(values.iter().any(
                |v| matches!(v, TermRef::Literal(l) if l.value() == "true" || l.value() == "1")
            )),
            // In the readers' order.
            Kind::Readers => json!(
                shapes::Reader::ALL
                    .iter()
                    .filter(|r| values.contains(&TermRef::NamedNode(r.iri().as_ref())))
                    .map(|r| r.name())
                    .collect::<Vec<_>>()
            ),
            _ => {
                let mut all: Vec<Value> = values.iter().map(|v| term_json(*v)).collect();
                all.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
                all.dedup();
                json!(all)
            }
        };
        out.insert(name.to_owned(), v);
    }
    Value::Object(out)
}

/// Sets the own set's settings (`"set": {...}` of an edit, #1168) on its `tts:ShapeSet` node:
/// the one an own file declares, else the dataset's own set in a new `_set.ttl`; a setting
/// an own file says elsewhere is taken from there. A key left
/// out is unchanged, `null` (or `false`, `[]`, `""`) removes it; `labelStrip` takes a regular
/// expression or a list of them.
fn set_settings(
    set: &Map<String, Value>,
    files: &mut Vec<SetFile>,
    graphs: &mut Vec<Graph>,
    changed: &mut Vec<bool>,
) -> Result<(), HttpError> {
    let bad = |m: String| HttpError::bad_request(format!("edit: {m}"));
    let shape_set = tts("ShapeSet");
    let mut values: Vec<(NamedNode, Vec<Term>)> = Vec::new();
    for (name, v) in set {
        let Some((_, p, kind)) = SET_SETTINGS.iter().find(|(n, _, _)| n == name) else {
            return Err(bad(format!(
                "unknown set setting {name}: the set's settings are {}",
                SET_SETTINGS.map(|(n, _, _)| n).join(", ")
            )));
        };
        let list = match v {
            Value::Null | Value::Bool(false) => Vec::new(),
            Value::String(t) if t.is_empty() => Vec::new(),
            Value::Array(l) => l.clone(),
            v => vec![v.clone()],
        };
        let mut objects = Vec::new();
        for v in &list {
            objects.push(match (kind, v) {
                (Kind::Text, Value::String(t)) => {
                    spareval::compile_own_pattern(t).map_err(|e| {
                        bad(format!("{name} {t:?} is not a regular expression: {e}"))
                    })?;
                    Term::from(Literal::new_simple_literal(t))
                }
                (Kind::Flag, Value::Bool(true)) => Literal::from(true).into(),
                (Kind::Readers, Value::String(r)) => shapes::Reader::from_name(r)
                    .map(|r| Term::from(r.iri()))
                    .ok_or_else(|| {
                        bad(format!(
                            "{name}: {r} is not a reader: the readers are {}",
                            shapes::Reader::ALL.map(|r| r.name()).join(", ")
                        ))
                    })?,
                (Kind::Iris, Value::String(i)) => NamedNode::new(i)
                    .map(Term::from)
                    .map_err(|e| bad(format!("{name}: {i} is not an IRI: {e}")))?,
                (_, v) => return Err(bad(format!("{name} can't be {v}"))),
            });
        }
        values.push((NamedNode::new_unchecked(*p), objects));
    }
    // The set reads each wherever an own file says it, so a change takes it from them all.
    for (p, _) in &values {
        for (i, g) in graphs.iter_mut().enumerate() {
            let old: Vec<Triple> = g.triples_for_predicate(p).map(|t| t.into_owned()).collect();
            for t in &old {
                g.remove(t);
            }
            if !old.is_empty() {
                changed[i] = true;
            }
        }
    }
    // The set node an own file declares, else a new file for it.
    let found = graphs.iter().enumerate().find_map(|(i, g)| {
        g.subjects_for_predicate_object(rdf::TYPE, &shape_set)
            .next()
            .map(|s| (i, s.into_owned()))
    });
    let (at, node) = match found {
        Some(f) => f,
        None => {
            if values.iter().all(|(_, o)| o.is_empty()) {
                return Ok(());
            }
            let node: NamedOrBlankNode = NamedNode::new_unchecked(super::LOCAL_SET).into();
            let mut g = Graph::new();
            g.insert(&Triple::new(node.clone(), rdf::TYPE, shape_set.clone()));
            let taken: Vec<String> = files.iter().map(|f| f.name.to_lowercase()).collect();
            let mut name = "_set.ttl".to_owned();
            let mut n = 2;
            while taken.contains(&name) {
                name = format!("_set_{n}.ttl");
                n += 1;
            }
            files.push(SetFile {
                name,
                text: String::new(),
            });
            graphs.push(g);
            changed.push(true);
            (graphs.len() - 1, node)
        }
    };
    for (p, objects) in values {
        for o in objects {
            graphs[at].insert(&Triple::new(node.clone(), p.clone(), o));
        }
    }
    changed[at] = true;
    Ok(())
}

/// The API name of a change's setting.
fn setting_name(c: &Change) -> &'static str {
    SETTINGS
        .iter()
        .find(|(_, p, _)| *p == c.predicate.as_str())
        .map_or("setting", |(n, _, _)| n)
}

/// The objects and triples of a `tts:validity` change (#1168): a path's IRI as the predicate,
/// or a node with `tts:start` and `tts:end`. A side left out of `{"start", "end"}` keeps what
/// `old` (the validity it replaces, in `g`) says, a path written in Turtle included; `null`
/// clears it.
fn validity(
    value: &Value,
    g: &Graph,
    old: &[Triple],
) -> Result<(Vec<Term>, Vec<Triple>), HttpError> {
    let bad = |m: &str| HttpError::bad_request(format!("edit: validity {m}"));
    let iri = |v: &Value| -> Result<Option<NamedNode>, HttpError> {
        match v {
            Value::Null => Ok(None),
            Value::String(s) if s.is_empty() => Ok(None),
            Value::String(s) => NamedNode::new(s)
                .map(Some)
                .map_err(|e| bad(&format!("{s}: {e}"))),
            v => Err(bad(&format!("{v} is not the IRI of a path"))),
        }
    };
    let Value::Object(o) = value else {
        return match value {
            Value::Null => Ok((Vec::new(), Vec::new())),
            _ => Err(bad(
                "is {\"path\"} or {\"start\", \"end\"}, or null to remove it",
            )),
        };
    };
    if let Some(path) = o.get("path") {
        if o.get("start").is_some_and(|v| !v.is_null())
            || o.get("end").is_some_and(|v| !v.is_null())
        {
            return Err(bad("takes a path, or a start and an end, not both"));
        }
        return Ok((iri(path)?.map(Term::from).into_iter().collect(), Vec::new()));
    }
    // The old node's sides, with what a complex path is made of.
    let old_node = old.iter().find_map(|t| match &t.object {
        Term::BlankNode(b) if g.object_for_subject_predicate(b, &sh("path")).is_none() => {
            Some(b.clone())
        }
        _ => None,
    });
    let node = tripletrail::oxigraph::model::BlankNode::default();
    let mut cells = Vec::new();
    for p in ["start", "end"] {
        match o.get(p) {
            Some(v) => {
                if let Some(v) = iri(v)? {
                    cells.push(Triple::new(node.clone(), tts(p), v));
                }
            }
            None => {
                let kept = old_node
                    .as_ref()
                    .and_then(|b| g.object_for_subject_predicate(b, &tts(p)));
                if let Some(kept) = kept {
                    cells.push(Triple::new(node.clone(), tts(p), kept.into_owned()));
                    if let Some(sub) = node_of(kept) {
                        let mut tree = Graph::new();
                        copy_shape(g, &mut tree, sub.as_ref());
                        cells.extend(tree.iter().map(|t| t.into_owned()));
                    }
                }
            }
        }
    }
    if cells.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    Ok((vec![node.into()], cells))
}

const IRI_TEMPLATE: &str = "http://w3id.org/tripletrail/shapes#iriTemplate";

/// Checks a `tts:iriTemplate` (#1098): each `{name}` is `uuid` or one of `keys`, the keys of
/// the shape's records, and the braces close.
fn iri_template(template: &str, keys: &[String]) -> Result<(), HttpError> {
    let bad = |m: String| HttpError::bad_request(format!("edit: iriTemplate {template}: {m}"));
    let mut rest = template;
    while let Some(start) = rest.find(['{', '}']) {
        if rest[start..].starts_with('}') {
            return Err(bad("a } without its {".to_owned()));
        }
        let end = rest[start..]
            .find('}')
            .ok_or_else(|| bad("a { is not closed".to_owned()))?;
        let name = &rest[start + 1..start + end];
        if name != "uuid" && !keys.iter().any(|k| k == name) {
            return Err(bad(format!(
                "{{{name}}} is no key of the shape: use {{uuid}} or one of {}",
                if keys.is_empty() {
                    "its keys (it has none)".to_owned()
                } else {
                    keys.join(", ")
                }
            )));
        }
        rest = &rest[start + end + 1..];
    }
    Ok(())
}

/// The node shapes of a graph: typed `sh:NodeShape`, or with a target class or property shapes.
pub(super) fn node_shapes(graph: &Graph) -> Vec<NamedOrBlankNode> {
    let mut out: Vec<NamedOrBlankNode> = Vec::new();
    let typed = graph
        .subjects_for_predicate_object(rdf::TYPE, &sh("NodeShape"))
        .map(NamedOrBlankNodeRef::into_owned);
    let others: Vec<NamedOrBlankNode> = [sh("targetClass"), sh("property")]
        .iter()
        .flat_map(|p| {
            graph
                .triples_for_predicate(p)
                .map(|t| t.subject.into_owned())
                .collect::<Vec<_>>()
        })
        .collect();
    // A property shape with property shapes of its own (sh:node) is not listed as a node shape.
    let properties: std::collections::HashSet<NamedOrBlankNode> = graph
        .triples_for_predicate(&sh("property"))
        .filter_map(|t| node_of(t.object))
        .collect();
    // Nor is a blank node that another shape holds: a member of `sh:or`, the shape of `sh:not`,
    // `sh:node` or `sh:qualifiedValueShape` (#2018). It has no address of its own.
    let held = |n: &NamedOrBlankNode| matches!(n, NamedOrBlankNode::BlankNode(b) if graph.triples_for_object(b).next().is_some());
    for n in typed.chain(others) {
        if !out.contains(&n) && !properties.contains(&n) && !held(&n) {
            out.push(n);
        }
    }
    out
}

pub(super) fn node_of(t: TermRef<'_>) -> Option<NamedOrBlankNode> {
    match t {
        TermRef::NamedNode(n) => Some(n.into_owned().into()),
        TermRef::BlankNode(b) => Some(b.into_owned().into()),
        _ => None,
    }
}

/// A term as the API gives it: an IRI as itself, a literal as its value.
fn term_json(t: TermRef<'_>) -> Value {
    match t {
        TermRef::NamedNode(n) => json!(n.as_str()),
        TermRef::Literal(l) => {
            let dt = l.datatype();
            if dt == xsd::BOOLEAN {
                json!(l.value() == "true")
            } else if let (true, Ok(i)) = (
                [xsd::INTEGER, xsd::INT, xsd::LONG].contains(&dt),
                l.value().parse::<i64>(),
            ) {
                json!(i)
            } else if [xsd::INTEGER, xsd::DECIMAL, xsd::DOUBLE, xsd::INT].contains(&dt) {
                l.value()
                    .parse::<f64>()
                    .map_or_else(|_| json!(l.value()), |v| json!(v))
            } else {
                json!(l.value())
            }
        }
        TermRef::BlankNode(_) => Value::Null,
        #[allow(unreachable_patterns)]
        _ => Value::Null,
    }
}

/// The settings of `subject` (a node or property shape): one value each, and the names by
/// language (`names`).
fn settings_of(graph: &Graph, subject: NamedOrBlankNodeRef<'_>) -> Map<String, Value> {
    let mut out = Map::new();
    // The settings set in a way the edit API can't give (#1168), as inTurtle is for constraints.
    let mut in_turtle: Vec<Value> = Vec::new();
    for (name, p, kind) in SETTINGS {
        let p = NamedNode::new_unchecked(p);
        let values: Vec<TermRef<'_>> = graph.objects_for_subject_predicate(subject, &p).collect();
        if values.is_empty() {
            continue;
        }
        if kind == Kind::Readers {
            // In the readers' order, then any other IRI.
            let mut names: Vec<(usize, Value)> = values
                .iter()
                .map(|v| match v {
                    TermRef::NamedNode(n) => shapes::Reader::ALL
                        .iter()
                        .position(|r| r.iri().as_ref() == *n)
                        .map_or_else(
                            || (usize::MAX, json!(n.as_str())),
                            |i| (i, json!(shapes::Reader::ALL[i].name())),
                        ),
                    _ => (usize::MAX, Value::Null),
                })
                .collect();
            names.sort_by_key(|n| n.0);
            let names: Vec<Value> = names.into_iter().map(|(_, v)| v).collect();
            out.insert(name.to_owned(), json!(names));
        } else if kind == Kind::Iris {
            let mut iris: Vec<Value> = values.iter().map(|v| term_json(*v)).collect();
            iris.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
            out.insert(name.to_owned(), json!(iris));
        } else if kind == Kind::Text {
            let mut by_lang = Map::new();
            for v in &values {
                if let TermRef::Literal(l) = v {
                    let lang = l.language().unwrap_or("");
                    by_lang.insert(
                        tripletrail::language::format_language_tag(lang).into_owned(),
                        json!(l.value()),
                    );
                }
            }
            let first = by_lang
                .get("")
                .or_else(|| by_lang.get("en"))
                .or_else(|| by_lang.values().next())
                .cloned()
                .unwrap_or(Value::Null);
            out.insert(name.to_owned(), first);
            if by_lang.len() > 1 || by_lang.keys().any(|k| !k.is_empty()) {
                out.insert(format!("{name}ByLanguage"), Value::Object(by_lang));
            }
        } else if kind == Kind::Classes {
            let classes = classes_json(graph, values[0]);
            if classes
                .as_array()
                .is_none_or(|l| l.is_empty() || l.iter().any(Value::is_null))
            {
                in_turtle.push(json!(name));
            }
            out.insert(name.to_owned(), classes);
        } else if kind == Kind::Validity {
            let (v, sides) = validity_json(graph, values[0]);
            in_turtle.extend(sides.into_iter().map(|s| json!(s)));
            out.insert(name.to_owned(), v);
        } else if kind == Kind::Path && !matches!(values[0], TermRef::NamedNode(_)) {
            // A complex path: only the Turtle shows it (#1168).
            in_turtle.push(json!(name));
            out.insert(name.to_owned(), Value::Null);
        } else {
            out.insert(name.to_owned(), term_json(values[0]));
        }
    }
    if !in_turtle.is_empty() {
        out.insert("settingsInTurtle".to_owned(), json!(in_turtle));
    }
    out
}

/// A `tts:validity` as the edit API takes it: `{"path"}` or `{"start", "end"}`, each an IRI,
/// with what is set in a way the API can't give (a sequence or inverse path): `validity` for
/// the whole, `validity.start` or `validity.end` for a side (shown as `null`).
fn validity_json(graph: &Graph, v: TermRef<'_>) -> (Value, Vec<&'static str>) {
    let mut turtle = Vec::new();
    let value = match v {
        TermRef::NamedNode(n) => json!({ "path": n.as_str() }),
        TermRef::BlankNode(b) => {
            let at = |p: &str| graph.object_for_subject_predicate(b, &tts(p));
            if let Some(path) = graph.object_for_subject_predicate(b, &sh("path")) {
                match path {
                    TermRef::NamedNode(n) => json!({ "path": n.as_str() }),
                    _ => {
                        turtle.push("validity");
                        json!({ "path": null })
                    }
                }
            } else {
                let mut side = |k: &'static str, name: &'static str| match at(k) {
                    Some(TermRef::NamedNode(n)) => json!(n.as_str()),
                    Some(_) => {
                        turtle.push(name);
                        Value::Null
                    }
                    None => Value::Null,
                };
                let start = side("start", "validity.start");
                let end = side("end", "validity.end");
                json!({ "start": start, "end": end })
            }
        }
        _ => {
            turtle.push("validity");
            Value::Null
        }
    };
    (value, turtle)
}

/// A path as text: an IRI, or the Turtle of a complex path.
fn path_of(graph: &Graph, property: NamedOrBlankNodeRef<'_>) -> Option<String> {
    match graph.object_for_subject_predicate(property, &sh("path"))? {
        TermRef::NamedNode(n) => Some(n.as_str().to_owned()),
        _ => Some("(a complex path)".to_owned()),
    }
}

/// The node shapes of each own file, by IRI.
fn files_by_shape(files: &[SetFile]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for f in files {
        if let Ok(g) = parse(&f.text) {
            for n in node_shapes(&g) {
                if let NamedOrBlankNode::NamedNode(n) = n {
                    out.entry(n.as_str().to_owned()).or_insert(f.name.clone());
                }
            }
        }
    }
    out
}

fn parse(text: &str) -> Result<Graph, String> {
    let mut g = Graph::new();
    for q in RdfParser::from_format(RdfFormat::Turtle).for_slice(text.as_bytes()) {
        let q = q.map_err(|e| e.to_string())?;
        g.insert(&Triple::from(q));
    }
    Ok(g)
}

/// The layers together, as the readers read them before projection: generated < pack < own.
fn layered(a: &Active) -> Graph {
    match &a.own {
        Some(own) => shapes::keep_profile(&shapes::overlay(&below_own(a), own), &a.generated),
        None => below_own(a),
    }
}

/// The layers under the own set: generated < pack < the shapes in the data (#1482).
fn below_own(a: &Active) -> Graph {
    let mut all = a.generated.clone();
    if let Some(pack) = &a.pack {
        all = shapes::overlay(&all, pack);
    }
    if let Some(data) = data_layer(a) {
        all = shapes::overlay(&all, data);
    }
    if a.pack.is_some() || a.data.is_some() {
        all = shapes::keep_profile(&all, &a.generated);
    }
    all
}

/// The shapes the data holds (#1482), when it holds any.
fn data_layer(a: &Active) -> Option<&Graph> {
    a.data.as_deref().map(|d| &d.graph)
}

fn has(graph: Option<&Graph>, node: &NamedOrBlankNode) -> bool {
    graph.is_some_and(|g| g.triples_for_subject(node).next().is_some())
}

/// The constraints the generator profiles from the data (#1186): a property's value list and
/// counts. They describe the data, and a write is not checked against them.
const PROFILED: [&str; 3] = ["in", "minCount", "maxCount"];

/// Whether property shape `p` comes from the generated layer alone (no pack or own file has it).
fn generated_only(a: &Active, p: &NamedOrBlankNode) -> bool {
    !has(a.own.as_ref(), p)
        && !has(a.pack.as_ref(), p)
        && !has(data_layer(a), p)
        && has(Some(&a.generated), p)
}

/// The profiled constraints of property shape `p` that only the generated layer gives it: the
/// readers keep them (`tripletrail::shapes::keep_profile`), and no file of the set says them.
fn profiled(a: &Active, p: &NamedOrBlankNode) -> Vec<&'static str> {
    let says = |g: Option<&Graph>, c: &NamedNode| {
        g.is_some_and(|g| g.object_for_subject_predicate(p, c).is_some())
    };
    PROFILED
        .into_iter()
        .filter(|name| {
            let c = sh(name);
            says(Some(&a.generated), &c)
                && !says(a.own.as_ref(), &c)
                && !says(a.pack.as_ref(), &c)
                && !says(data_layer(a), &c)
        })
        .collect()
}

/// Takes from `p` in `g` the profiled constraints (with their lists), except `keep`, the one a
/// change sets: copied into an own file, they would be checked (#1186).
fn drop_profiled(g: &mut Graph, p: NamedOrBlankNodeRef<'_>, keep: &NamedNode) {
    for predicate in shapes::profiled_predicates() {
        if predicate == *keep {
            continue;
        }
        let old: Vec<Triple> = g
            .triples_for_subject(p)
            .filter(|t| t.predicate == predicate.as_ref())
            .map(|t| t.into_owned())
            .collect();
        for t in &old {
            g.remove(t);
            constraints::remove_unused(g, t.object.as_ref());
        }
    }
}

/// `GET …/shapes/outline`.
pub(crate) fn outline(
    state: &State,
    entry: &Entry,
    folder: Option<&Path>,
    params: &Params,
) -> Result<Value, HttpError> {
    Ok(outline_and_shapes(state, entry, folder, params)?.0)
}

/// The outline, and the layers together that it reads (the diagram's superclasses, #1106).
pub(crate) fn outline_and_shapes(
    state: &State,
    entry: &Entry,
    folder: Option<&Path>,
    params: &Params,
) -> Result<(Value, Graph), HttpError> {
    let a = active(state, entry, params, &View::default(), None)?;
    let all = layered(&a);
    let own = folder.map(own_files).transpose()?.flatten();
    let files = own
        .as_ref()
        .map(|(_, f)| files_by_shape(f))
        .unwrap_or_default();
    let classes_of = |n: &NamedOrBlankNode| -> Vec<Value> {
        all.objects_for_subject_predicate(n, &sh("targetClass"))
            .map(term_json)
            .collect()
    };
    // The instances of each class, as its generated shape counts them.
    let counted: HashMap<String, u64> = node_shapes(&a.generated)
        .iter()
        .filter_map(|n| {
            let one = |p: NamedNode| a.generated.object_for_subject_predicate(n, &p);
            match (one(sh("targetClass"))?, one(tts("instances"))?) {
                (TermRef::NamedNode(c), TermRef::Literal(l)) => {
                    Some((c.as_str().to_owned(), l.value().parse().ok()?))
                }
                _ => None,
            }
        })
        .collect();
    let mut list: Vec<Value> = node_shapes(&all)
        .into_iter()
        .map(|n| {
            let layer = if has(a.own.as_ref(), &n) {
                "own"
            } else if has(data_layer(&a), &n) {
                "data"
            } else if has(a.pack.as_ref(), &n) {
                "pack"
            } else {
                "generated"
            };
            let below = match layer {
                "own" => {
                    has(data_layer(&a), &n)
                        || has(a.pack.as_ref(), &n)
                        || has(Some(&a.generated), &n)
                }
                "data" => has(a.pack.as_ref(), &n) || has(Some(&a.generated), &n),
                "pack" => has(Some(&a.generated), &n),
                _ => false,
            };
            let mut properties: Vec<Value> = all
                .objects_for_subject_predicate(&n, &sh("property"))
                .filter_map(node_of)
                .map(|p| {
                    let mut v = settings_of(&all, p.as_ref());
                    v.insert("path".into(), json!(path_of(&all, p.as_ref())));
                    v.insert(
                        "constraints".into(),
                        Value::Object(constraints::of(&all, p.as_ref())),
                    );
                    // What it links to or holds, for the diagram: sh:class, else sh:datatype.
                    if let Some(TermRef::NamedNode(t)) =
                        all.object_for_subject_predicate(&p, &sh("class"))
                    {
                        v.insert("class".into(), json!(t.as_str()));
                    }
                    if let Some(d) = common_datatype(&datatypes_of(&all, p.as_ref())) {
                        v.insert("datatype".into(), json!(d.as_str()));
                    }
                    if let NamedOrBlankNode::NamedNode(iri) = &p {
                        v.insert("iri".into(), json!(iri.as_str()));
                    }
                    // Found in the data, and not checked (#1186).
                    {
                        let found: Vec<&str> = profiled(&a, &p)
                            .into_iter()
                            .filter(|c| v["constraints"].get(*c).is_some())
                            .collect();
                        if !found.is_empty() {
                            v.insert("profiled".into(), json!(found));
                        }
                    }
                    Value::Object(v)
                })
                .collect();
            // In the readers' order: sh:order, then the path.
            properties.sort_by(|a, b| {
                let o = |v: &Value| v["order"].as_f64().unwrap_or(f64::MAX);
                o(a).total_cmp(&o(b))
                    .then_with(|| a["path"].as_str().cmp(&b["path"].as_str()))
            });
            let mut v = settings_of(&all, n.as_ref());
            let iri = match &n {
                NamedOrBlankNode::NamedNode(i) => json!(i.as_str()),
                NamedOrBlankNode::BlankNode(_) => Value::Null,
            };
            v.insert("iri".into(), iri.clone());
            v.insert("classes".into(), json!(classes_of(&n)));
            v.insert(
                "constraints".into(),
                Value::Object(constraints::of(&all, n.as_ref())),
            );
            v.insert("layer".into(), json!(layer));
            v.insert("overrides".into(), json!(below));
            // Whether it changes the shape below (`tts:refines`) rather than replacing it.
            let refines = matches!(
                all.object_for_subject_predicate(&n, &tts("refines")),
                Some(TermRef::Literal(l)) if l.value() == "true"
            );
            v.insert("refines".into(), json!(below && refines));
            if let Some(file) = iri.as_str().and_then(|i| files.get(i)) {
                v.insert("file".into(), json!(file));
            }
            // The graphs of the data that hold it (#1482): `null` is the default graph.
            if let (Some(data), NamedOrBlankNode::NamedNode(iri)) = (&a.data, &n)
                && let Some(graphs) = data.homes.get(iri)
            {
                let graphs: Vec<Value> = graphs
                    .iter()
                    .map(|g| g.as_ref().map_or(Value::Null, |g| json!(g.as_str())))
                    .collect();
                v.insert("graphs".into(), json!(graphs));
            }
            if let Some(TermRef::Literal(l)) =
                all.object_for_subject_predicate(&n, &tts("instances"))
            {
                v.insert("instances".into(), json!(l.value().parse::<u64>().ok()));
            } else if let [class] = classes_of(&n).as_slice()
                && let Some(count) = class.as_str().and_then(|c| counted.get(c))
            {
                // A shape that has no count of its own, as one in the data: its class's (#1742).
                v.insert("instances".into(), json!(count));
            }
            v.insert("properties".into(), json!(properties));
            Value::Object(v)
        })
        .collect();
    // By label, then IRI.
    list.sort_by_key(|v| {
        (
            v["label"]
                .as_str()
                .or(v["name"].as_str())
                .unwrap_or("")
                .to_lowercase(),
            v["iri"].as_str().unwrap_or("").to_owned(),
        )
    });
    let bound = folder.and_then(Binding::read);
    let outline = json!({
        "dataset": entry.name,
        "source": a.source,
        "version": folder.and_then(current),
        "versions": folder.map(versions).unwrap_or_default(),
        "bound": bound.as_ref().map(|b| b.url.clone()),
        "editable": folder.is_some() && bound.is_none() && entry.mode != crate::admin::Mode::ReadOnly,
        "settings": SETTINGS.map(|(n, _, _)| n),
        "constraints": constraints::CONSTRAINTS.map(|(n, _, _)| n).to_vec(),
        "profiles": profiles_of(&all),
        "groups": groups_of(&all),
        "set": set_settings_of(a.own.as_ref()),
        "shapes": list,
    });
    Ok((outline, all))
}

/// The profiles the shapes name: those declared (`a tts:Profile`) and those a shape is in,
/// with their label and the number of node shapes in each.
fn profiles_of(all: &Graph) -> Vec<Value> {
    let in_profile = tts("inProfile");
    let mut iris: Vec<NamedNode> = all
        .subjects_for_predicate_object(rdf::TYPE, &tts("Profile"))
        .filter_map(|s| match s {
            NamedOrBlankNodeRef::NamedNode(n) => Some(n.into_owned()),
            _ => None,
        })
        .chain(
            all.triples_for_predicate(&in_profile)
                .filter_map(|t| match t.object {
                    TermRef::NamedNode(n) => Some(n.into_owned()),
                    _ => None,
                }),
        )
        .collect();
    iris.sort();
    iris.dedup();
    iris.iter()
        .map(|p| {
            let label = [
                skos("prefLabel"),
                NamedNode::new_unchecked(rdfs::LABEL.as_str()),
            ]
            .iter()
            .find_map(|l| match all.object_for_subject_predicate(p, l) {
                Some(TermRef::Literal(l)) => Some(l.value().to_owned()),
                _ => None,
            });
            let shapes = all.subjects_for_predicate_object(&in_profile, p).count();
            json!({ "iri": p.as_str(), "label": label, "shapes": shapes })
        })
        .collect()
}

/// The property groups (#1137): those declared (`a sh:PropertyGroup`) and those a property
/// shape is in, with their label (by language), `sh:order` and the number of property shapes
/// in each, in order.
fn groups_of(all: &Graph) -> Vec<Value> {
    let vocabulary = parse(shapes::VOCABULARY).unwrap_or_default();
    let group = sh("group");
    let mut iris: Vec<NamedNode> = all
        .subjects_for_predicate_object(rdf::TYPE, &sh("PropertyGroup"))
        .filter_map(|s| match s {
            NamedOrBlankNodeRef::NamedNode(n) => Some(n.into_owned()),
            _ => None,
        })
        .chain(
            all.triples_for_predicate(&group)
                .filter_map(|t| match t.object {
                    TermRef::NamedNode(n) => Some(n.into_owned()),
                    _ => None,
                }),
        )
        .collect();
    iris.sort();
    iris.dedup();
    let label = NamedNode::new_unchecked(rdfs::LABEL.as_str());
    let mut out: Vec<Value> = iris
        .iter()
        .map(|g| {
            // Declared in the shapes, else the vocabulary's own (`tts:Group-Links`).
            let from = if all.triples_for_subject(g).next().is_some() {
                all
            } else {
                &vocabulary
            };
            let mut by_language = Map::new();
            for l in from.objects_for_subject_predicate(g, &label) {
                if let TermRef::Literal(l) = l {
                    let lang = l.language().unwrap_or("");
                    by_language.insert(
                        tripletrail::language::format_language_tag(lang).into_owned(),
                        json!(l.value()),
                    );
                }
            }
            let first = by_language
                .get("")
                .or_else(|| by_language.get("en"))
                .or_else(|| by_language.values().next())
                .cloned();
            let order = match from.object_for_subject_predicate(g, &sh("order")) {
                Some(TermRef::Literal(l)) => l.value().parse::<f64>().ok(),
                _ => None,
            };
            let properties = all.subjects_for_predicate_object(&group, g).count();
            json!({ "iri": g.as_str(), "label": first, "labelByLanguage": by_language,
                    "order": order, "properties": properties })
        })
        .collect();
    out.sort_by(|a, b| {
        let o = |v: &Value| v["order"].as_f64().unwrap_or(f64::MAX);
        o(a).total_cmp(&o(b))
            .then_with(|| a["iri"].as_str().cmp(&b["iri"].as_str()))
    });
    out
}

fn skos(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("http://www.w3.org/2004/02/skos/core#{local}"))
}

/// Whether two language tags are the same, whatever their case.
fn same_language(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// One change: `{shape, path?, setting, value, lang?}`. `value: null` removes the setting.
struct Change {
    shape: NamedNode,
    path: Option<NamedNode>,
    predicate: NamedNode,
    kind: Kind,
    value: Value,
    lang: Option<String>,
    /// A SHACL Core constraint (`constraint`) rather than a setting: its name and form.
    constraint: Option<(&'static str, Form)>,
}

fn change(v: &Value) -> Result<Change, HttpError> {
    let bad = |m: &str| HttpError::bad_request(format!("edit: {m}"));
    let shape = v["shape"]
        .as_str()
        .ok_or_else(|| bad("each change names its node shape as shape"))?;
    let shape = NamedNode::new(shape).map_err(|e| bad(&format!("shape {shape}: {e}")))?;
    let path = match v.get("path") {
        None | Some(Value::Null) => None,
        Some(Value::String(p)) => {
            Some(NamedNode::new(p).map_err(|e| bad(&format!("path {p}: {e}")))?)
        }
        Some(_) => return Err(bad("path is the IRI of the property")),
    };
    let lang = v["lang"]
        .as_str()
        .filter(|l| !l.is_empty())
        .map(str::to_owned);
    let value = v.get("value").cloned().unwrap_or(Value::Null);
    if let Some(name) = v.get("constraint") {
        let name = name
            .as_str()
            .ok_or_else(|| bad("constraint is the name of a SHACL constraint"))?;
        let (predicate, form, on) = constraints::constraint(name)?;
        match (on, &path) {
            (On::Property, None) => {
                return Err(bad(&format!(
                    "{name} is a constraint of a property shape: give its path"
                )));
            }
            (On::Node, Some(_)) => {
                return Err(bad(&format!(
                    "{name} is a constraint of a node shape: give no path"
                )));
            }
            _ => {}
        }
        let name = constraints::by_predicate(predicate.as_str()).map_or("", |(n, _)| n);
        return Ok(Change {
            shape,
            path,
            predicate,
            // A message replaces the values of its language only, as a text setting does.
            kind: if form == Form::Text {
                Kind::Text
            } else {
                Kind::Iri
            },
            value,
            lang,
            constraint: Some((name, form)),
        });
    }
    let name = v["setting"]
        .as_str()
        .ok_or_else(|| bad("each change names its setting or its constraint"))?;
    let (predicate, kind) = setting(name)?;
    if kind == Kind::Iris && path.is_some() {
        return Err(bad(
            "profiles are set on node shapes: property shapes take their node shape's",
        ));
    }
    // #1098: settings of one kind of shape only.
    match (name, &path) {
        ("iriTemplate" | "searchable" | "mergeBelow" | "labelPath" | "validity", Some(_)) => {
            return Err(bad(&format!(
                "{name} is a setting of a node shape: give no path"
            )));
        }
        ("colorBy" | "orderedPeriod" | "colorClasses", None) => {
            return Err(bad(&format!(
                "{name} is a setting of a property shape: give its path"
            )));
        }
        _ => {}
    }
    Ok(Change {
        shape,
        path,
        predicate,
        kind,
        value,
        lang,
        constraint: None,
    })
}

/// The objects a change sets: none removes the setting.
fn objects(c: &Change) -> Result<Vec<Term>, HttpError> {
    let bad = |m: String| HttpError::bad_request(format!("edit: {m}"));
    if c.kind == Kind::Iris {
        let list = match &c.value {
            Value::Null => Vec::new(),
            Value::Array(list) => list.clone(),
            v => vec![v.clone()],
        };
        return list
            .iter()
            .map(|v| {
                v.as_str()
                    .and_then(|i| NamedNode::new(i).ok())
                    .map(Term::from)
                    .ok_or_else(|| bad(format!("{v} is not an IRI")))
            })
            .collect();
    }
    if c.kind == Kind::Readers {
        let list = match &c.value {
            Value::Null => Vec::new(),
            Value::Array(list) => list.clone(),
            v => vec![v.clone()],
        };
        return list
            .iter()
            .map(|r| {
                r.as_str()
                    .and_then(shapes::Reader::from_name)
                    .map(|r| Term::from(r.iri()))
                    .ok_or_else(|| {
                        bad(format!(
                            "{r} is not a reader: the readers are {}",
                            shapes::Reader::ALL.map(|r| r.name()).join(", ")
                        ))
                    })
            })
            .collect();
    }
    Ok(object(c)?.into_iter().collect())
}

/// The object a change sets, or `None` to remove the setting.
fn object(c: &Change) -> Result<Option<Term>, HttpError> {
    let bad = |m: String| HttpError::bad_request(format!("edit: {m}"));
    let name = c.predicate.as_str();
    Ok(match (&c.value, c.kind) {
        (Value::Null, _) => None,
        (Value::String(s), _) if s.is_empty() => None,
        (Value::String(s), Kind::Text) => Some(match &c.lang {
            Some(l) => Literal::new_language_tagged_literal(s, l)
                .map_err(|e| bad(format!("lang {l}: {e}")))?
                .into(),
            None => Literal::new_simple_literal(s).into(),
        }),
        (Value::Number(n), Kind::Number) => {
            let dt = if n.is_f64() {
                xsd::DECIMAL
            } else {
                xsd::INTEGER
            };
            let text = crate::json_number::lexical(n, dt)
                .ok_or_else(|| bad(format!("{name}: {n} is too large or too small")))?;
            Some(Literal::new_typed_literal(text, dt).into())
        }
        (Value::String(s), Kind::Number) => {
            s.parse::<f64>()
                .map_err(|_| bad(format!("{name} is a number, not {s}")))?;
            let dt = if s.contains(['.', 'e', 'E']) {
                xsd::DECIMAL
            } else {
                xsd::INTEGER
            };
            Some(Literal::new_typed_literal(s.trim(), dt).into())
        }
        (Value::Bool(b), Kind::Flag) => {
            // false is the default: no triple.
            b.then(|| Literal::new_typed_literal("true", xsd::BOOLEAN).into())
        }
        (Value::Bool(b), Kind::Bool) => Some(Literal::from(*b).into()),
        (Value::String(s), Kind::Bool) if s == "true" || s == "false" => {
            Some(Literal::from(s == "true").into())
        }
        (Value::String(s), Kind::Path) => Some(
            NamedNode::new(s)
                .map_err(|e| bad(format!("{name} is the IRI of a property path: {e}")))?
                .into(),
        ),
        (Value::String(s), Kind::Iri) => Some(
            NamedNode::new(s)
                .map_err(|e| bad(format!("{name} is an IRI: {e}")))?
                .into(),
        ),
        (v, _) => return Err(bad(format!("{name} can't be {v}"))),
    })
}

/// The subject a change is about in `graph`: the node shape, or its property shape with the
/// path.
fn subject(graph: &Graph, c: &Change) -> Option<NamedOrBlankNode> {
    let node: NamedOrBlankNode = c.shape.clone().into();
    graph.triples_for_subject(&node).next()?;
    match &c.path {
        None => Some(node),
        Some(path) => graph
            .objects_for_subject_predicate(&node, &sh("property"))
            .filter_map(node_of)
            .find(|p| {
                graph.object_for_subject_predicate(p, &sh("path"))
                    == Some(TermRef::NamedNode(path.as_ref()))
            }),
    }
}

/// The layers together as a change reads them, read once and only when one needs them.
struct Layers<'a> {
    state: &'a State,
    entry: &'a Entry,
    params: &'a Params,
    view: &'a View,
    /// Without the own set: for a change of a shape in the data, which lies under it.
    below_own: bool,
    read: Option<(Active, Graph)>,
}

impl Layers<'_> {
    fn read(&mut self) -> Result<&(Active, Graph), HttpError> {
        if self.read.is_none() {
            let a = active(self.state, self.entry, self.params, self.view, None)?;
            let all = if self.below_own {
                below_own(&a)
            } else {
                layered(&a)
            };
            self.read = Some((a, all));
        }
        self.read
            .as_ref()
            .ok_or_else(|| crate::internal("the layers were just read"))
    }
}

/// A shape of the layers below made the own set's: a file of its own, named as `files_of`
/// names the whole shape, holding a shape that refines it (`tts:refines`): what is changed, so
/// that the rest, and properties added to the data later, still come from below. Its index in
/// `graphs`.
pub(super) fn refine_from(
    below: &Graph,
    shape: &NamedNode,
    files: &mut Vec<SetFile>,
    graphs: &mut Vec<Graph>,
    changed: &mut Vec<bool>,
) -> Result<usize, HttpError> {
    let node: NamedOrBlankNode = shape.clone().into();
    if below.triples_for_subject(&node).next().is_none() {
        return Err(HttpError(404, format!("No node shape {shape}")));
    }
    let mut whole = Graph::new();
    copy_shape(below, &mut whole, node.as_ref());
    let mut part = Graph::new();
    for t in below.triples_for_subject(&node) {
        if [rdf::TYPE, sh("targetClass").as_ref()].contains(&t.predicate) {
            part.insert(t);
        }
    }
    part.insert(&Triple::new(
        shape.clone(),
        tts("refines"),
        Literal::new_typed_literal("true", xsd::BOOLEAN),
    ));
    let name = shapes::files_of(&whole)
        .into_iter()
        .next()
        .map_or_else(|| "shape.ttl".to_owned(), |f| f.name);
    files.push(SetFile {
        name: free_name(files, &name),
        text: String::new(),
    });
    graphs.push(part);
    changed.push(true);
    Ok(graphs.len() - 1)
}

/// `name`, or `{stem}_2.ttl`, `_3`… when a file of the set has that name already (any case).
pub(super) fn free_name(files: &[SetFile], name: &str) -> String {
    let taken: Vec<String> = files.iter().map(|f| f.name.to_lowercase()).collect();
    let stem = name.trim_end_matches(".ttl");
    let mut out = name.to_owned();
    let mut n = 2;
    while taken.contains(&out.to_lowercase()) {
        out = format!("{stem}_{n}.ttl");
        n += 1;
    }
    out
}

/// Copies `node` and what it reaches through blank nodes and `sh:property` into `out`.
pub(super) fn copy_shape(from: &Graph, out: &mut Graph, node: NamedOrBlankNodeRef<'_>) {
    let mut todo = vec![node.into_owned()];
    let mut seen = std::collections::HashSet::new();
    while let Some(s) = todo.pop() {
        if !seen.insert(s.clone()) {
            continue;
        }
        for t in from.triples_for_subject(&s) {
            out.insert(t);
            let follow = matches!(t.object, TermRef::BlankNode(_))
                || (t.predicate == sh("property").as_ref()
                    && matches!(t.object, TermRef::NamedNode(_)));
            if follow && let Some(o) = node_of(t.object) {
                todo.push(o);
            }
        }
    }
}

/// Makes one change in `g`, which holds its node shape: a file of the own set, or the shape as
/// a graph of the data holds it (#1512).
fn change_in(g: &mut Graph, c: &Change, layers: &mut Layers<'_>) -> Result<(), HttpError> {
    let node: NamedOrBlankNode = c.shape.clone().into();
    // A refining shape takes what it changes from below: a property shape whole (it
    // replaces the one below with its path), a setting with its values below (it replaces
    // them, in every language).
    let refining = g.contains(&Triple::new(
        c.shape.clone(),
        tts("refines"),
        Literal::new_typed_literal("true", xsd::BOOLEAN),
    ));
    if refining {
        let (active, from) = layers.read()?;
        match &c.path {
            Some(_) if subject(g, c).is_none() => {
                if let Some(p) = subject(from, c) {
                    copy_shape(from, g, p.as_ref());
                    g.insert(&Triple::new(c.shape.clone(), sh("property"), p.clone()));
                    // A generated property's value list and counts describe the data and
                    // follow it; copied here they would be frozen into rules, unasked
                    // (#1186). The readers keep them from the generated layer.
                    if generated_only(active, &p) {
                        drop_profiled(g, p.as_ref(), &c.predicate);
                    }
                }
            }
            None if g
                .object_for_subject_predicate(&node, &c.predicate)
                .is_none() =>
            {
                let values: Vec<Triple> = from
                    .triples_for_subject(&node)
                    .filter(|t| t.predicate == c.predicate.as_ref())
                    .map(|t| t.into_owned())
                    .collect();
                for t in &values {
                    g.insert(t);
                    // A value that is a node (a validity, colour classes) comes whole.
                    if let Some(sub) = node_of(t.object.as_ref())
                        && matches!(sub, NamedOrBlankNode::BlankNode(_))
                    {
                        copy_shape(from, g, sub.as_ref());
                    }
                }
            }
            _ => {}
        }
    }
    let checked = match (&c.value, c.kind) {
        (Value::Null, _) => false,
        (Value::String(t), _) if t.is_empty() => false,
        (_, Kind::Path | Kind::Validity) => true,
        _ => c.predicate.as_str() == IRI_TEMPLATE,
    };
    if checked {
        // The shape's records as the API reads them: the property shapes of every shape of
        // its class, below and here (a refining shape adds to those it refines), gathered
        // on this one.
        let (_, from) = layers.read()?;
        let target = sh("targetClass");
        let classes: Vec<Term> = [from, &*g]
            .iter()
            .flat_map(|g| g.objects_for_subject_predicate(&node, &target))
            .map(TermRef::into_owned)
            .collect();
        let mut shape = Graph::new();
        for g in [from, &*g] {
            let mut of_class: Vec<NamedOrBlankNode> = classes
                .iter()
                .flat_map(|c| g.subjects_for_predicate_object(&target, c))
                .map(NamedOrBlankNodeRef::into_owned)
                .collect();
            of_class.push(node.clone());
            for n in of_class {
                copy_shape(g, &mut shape, n.as_ref());
                let properties: Vec<Term> = g
                    .objects_for_subject_predicate(&n, &sh("property"))
                    .map(TermRef::into_owned)
                    .collect();
                for p in properties {
                    shape.insert(&Triple::new(node.clone(), sh("property"), p));
                }
            }
        }
        match (&c.value, c.kind) {
            (Value::String(template), Kind::Text) => {
                iri_template(template, &crate::rest::record_keys(&shape, node.as_ref()))?;
            }
            (value, _) => {
                let paths: Vec<String> = shape
                    .objects_for_subject_predicate(&node, &sh("property"))
                    .filter_map(node_of)
                    .filter_map(
                        |p| match shape.object_for_subject_predicate(&p, &sh("path")) {
                            Some(TermRef::NamedNode(n)) => Some(n.as_str().to_owned()),
                            _ => None,
                        },
                    )
                    .collect();
                let given: Vec<&Value> = match value {
                    Value::Object(o) => o.values().filter(|v| !v.is_null()).collect(),
                    v => vec![v],
                };
                for v in given {
                    let Some(path) = v.as_str() else {
                        return Err(HttpError::bad_request(format!(
                            "edit: {}: {v} is not the IRI of a path",
                            setting_name(c)
                        )));
                    };
                    if !paths.iter().any(|p| p == path) {
                        return Err(HttpError::bad_request(format!(
                            "edit: {} {path}: no property shape of {} has this path",
                            setting_name(c),
                            c.shape
                        )));
                    }
                }
            }
        }
    }
    // A range bound takes the property's datatype (#1304): its own shape's, else the one
    // below (the generated shape's, from the data).
    let range = c
        .constraint
        .is_some_and(|(n, _)| constraints::RANGE.contains(&n));
    let typed =
        |g: &Graph| subject(g, c).and_then(|s| common_datatype(&datatypes_of(g, s.as_ref())));
    let datatype = if range {
        typed(g).or_else(|| layers.read().ok().and_then(|(_, from)| typed(from)))
    } else {
        None
    };
    let subject = subject(g, c).ok_or_else(|| {
        HttpError(
            404,
            format!(
                "Node shape {} has no property shape for {}",
                c.shape,
                c.path.as_ref().map_or("?", |p| p.as_str())
            ),
        )
    })?;
    // The values the change replaces: for a text, those of its language only.
    let old: Vec<Triple> = g
        .triples_for_subject(&subject)
        .filter(|t| t.predicate == c.predicate.as_ref())
        .filter(|t| {
            c.kind != Kind::Text
                || matches!(t.object, TermRef::Literal(l) if same_language(l.language(), c.lang.as_deref()))
        })
        .map(|t| t.into_owned())
        .collect();
    let (new, cells) = match c.constraint {
        Some((name, form)) => {
            let (mut new, cells) = constraints::objects(name, form, &c.value, c.lang.as_deref())?;
            if range && let Some(t) = new.pop() {
                new.push(constraints::bound(
                    name,
                    t,
                    datatype.as_ref().map(|d| d.as_ref()),
                    &c.value,
                )?);
            }
            (new, cells)
        }
        None if c.kind == Kind::Validity => validity(&c.value, g, &old)?,
        None if c.kind == Kind::Classes => color_classes(&c.value)?,
        None => (objects(c)?, Vec::new()),
    };
    for t in &old {
        g.remove(t);
        // The cells of a list it held.
        constraints::remove_unused(g, t.object.as_ref());
    }
    for o in new {
        g.insert(&Triple::new(subject.clone(), c.predicate.clone(), o));
    }
    for t in &cells {
        g.insert(t);
    }
    Ok(())
}

/// `held`, the triples of `shape` in a graph of the data, with the changes of `body` made
/// (`{"changes": [...], "properties": [...]}`, as [`edit`] takes them, all of this shape)
/// (#1512). `properties` only adds property shapes (#1647), before the changes, which can then set
/// what they hold.
pub(super) fn changed(
    state: &State,
    entry: &Entry,
    view: &View,
    shape: &NamedNode,
    held: &Graph,
    body: &Value,
) -> Result<Graph, HttpError> {
    let usage = || {
        HttpError::bad_request(
            "A shape in the data takes {\"changes\"?: [{shape, path?, setting or constraint, value, lang?}], \"properties\"?: [{shape, path, datatype? or class? or node?, name?, lang?}]}, each of this shape",
        )
    };
    let body = body.as_object().ok_or_else(usage)?;
    let list = |key: &str| match body.get(key) {
        None => Ok([].as_slice()),
        Some(v) => v.as_array().map(Vec::as_slice).ok_or_else(usage),
    };
    let (changes, properties) = (list("changes")?, list("properties")?);
    if (changes.is_empty() && properties.is_empty())
        || body.keys().any(|k| k != "changes" && k != "properties")
    {
        return Err(usage());
    }
    let changes = changes.iter().map(change).collect::<Result<Vec<_>, _>>()?;
    if changes.iter().any(|c| c.shape != *shape) {
        return Err(usage());
    }
    let params = Params(Vec::new());
    let mut layers = Layers {
        state,
        entry,
        params: &params,
        view,
        below_own: true,
        read: None,
    };
    let mut g = held.clone();
    for p in properties {
        super::structure::add_in(&mut g, shape, p)?;
    }
    for c in &changes {
        change_in(&mut g, c, &mut layers)?;
    }
    Ok(g)
}

/// `POST …/shapes/edit` with `{"changes": [...]}`: the changes made in the own set's files
/// (a shape of a lower layer is first copied into a file of its own, which then overrides it)
/// and written as its next version. With `dry=true`, nothing is written: the answer gives the
/// files as they would be.
pub(crate) fn edit(
    state: &State,
    entry: &Entry,
    folder: &Path,
    params: &Params,
    body: &Value,
    by: Option<&str>,
) -> Result<Value, HttpError> {
    let empty = Vec::new();
    let declared = body["profiles"].as_array().unwrap_or(&empty);
    let groups = body["groups"].as_array().unwrap_or(&empty);
    let changes = body["changes"]
        .as_array()
        .or(Some(&empty))
        .filter(|c| {
            !c.is_empty()
                || !declared.is_empty()
                || !groups.is_empty()
                || body["set"].is_object()
                || super::structure::any(body)
        })
        .ok_or_else(|| {
            HttpError::bad_request(
                "edit takes {\"changes\": [{shape, path?, setting or constraint, value, lang?}], \"shapes\"?: [{iri, targetClass?, name?, lang?, delete?}], \"properties\"?: [{shape, path, datatype? or class? or node?, name?, delete?}], \"profiles\"?: [{iri, label}], \"groups\"?: [{iri, label?, lang?, order?}], \"set\"?: {labelStrip?, mostSpecificOnly?, hidesGenerated?, qualityReport?}}",
            )
        })?
        .iter()
        .map(change)
        .collect::<Result<Vec<_>, _>>()?;
    let dry = super::dry_run(params)?;
    let _write = WRITES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut files = own_files(folder)?.map(|(_, f)| f).unwrap_or_default();
    let mut graphs: Vec<Graph> = files
        .iter()
        .map(|f| parse(&f.text).map_err(|e| HttpError(422, format!("{}: {e}", f.name))))
        .collect::<Result<_, _>>()?;
    let mut changed = vec![false; files.len()];
    let view = View::default();
    let mut layers = Layers {
        state,
        entry,
        params,
        view: &view,
        below_own: false,
        read: None,
    };
    // The layers under the own set alone (generated < pack), for what the own set only
    // refines (#1229): a shape the own set made itself is not among them.
    let mut under_own: Option<Graph> = None;
    // Profiles declared, with their labels, in the file that declares profiles (or a new
    // `profiles.ttl`).
    for p in declared {
        let bad = |m: &str| HttpError::bad_request(format!("edit: profiles: {m}"));
        let iri = p["iri"]
            .as_str()
            .ok_or_else(|| bad("each profile has an iri"))?;
        let iri = NamedNode::new(iri).map_err(|e| bad(&format!("{iri}: {e}")))?;
        let label = p["label"].as_str().filter(|l| !l.trim().is_empty());
        let kind = Triple::new(iri.clone(), rdf::TYPE, tts("Profile"));
        let at = match graphs.iter().position(|g| g.contains(&kind)).or_else(|| {
            graphs.iter().position(|g| {
                g.subjects_for_predicate_object(rdf::TYPE, &tts("Profile"))
                    .next()
                    .is_some()
            })
        }) {
            Some(i) => i,
            None => {
                let taken: Vec<String> = files.iter().map(|f| f.name.to_lowercase()).collect();
                let mut name = "profiles.ttl".to_owned();
                let mut n = 2;
                while taken.contains(&name) {
                    name = format!("profiles_{n}.ttl");
                    n += 1;
                }
                files.push(SetFile {
                    name,
                    text: String::new(),
                });
                graphs.push(Graph::new());
                changed.push(true);
                graphs.len() - 1
            }
        };
        let g = &mut graphs[at];
        g.insert(&kind);
        if let Some(label) = label {
            let old: Vec<Triple> = g
                .triples_for_subject(&iri)
                .filter(|t| t.predicate == skos("prefLabel").as_ref())
                .map(|t| t.into_owned())
                .collect();
            for t in &old {
                g.remove(t);
            }
            g.insert(&Triple::new(
                iri.clone(),
                skos("prefLabel"),
                Literal::new_simple_literal(label.trim()),
            ));
        }
        changed[at] = true;
    }
    // Property groups (#1137): made, renamed and ordered, in the own file that declares the
    // group, else in the one that declares groups (or a new `groups.ttl`). A group of a lower
    // layer is copied first, so that what is not changed (its other languages) stays.
    for spec in groups {
        let bad = |m: &str| HttpError::bad_request(format!("edit: groups: {m}"));
        let iri = spec["iri"]
            .as_str()
            .ok_or_else(|| bad("each group has an iri"))?;
        let iri = NamedNode::new(iri).map_err(|e| bad(&format!("{iri}: {e}")))?;
        let kind = Triple::new(iri.clone(), rdf::TYPE, sh("PropertyGroup"));
        let declares = |g: &Graph| {
            g.subjects_for_predicate_object(rdf::TYPE, &sh("PropertyGroup"))
                .next()
                .is_some()
        };
        let at = match graphs
            .iter()
            .position(|g| g.triples_for_subject(&iri).next().is_some())
            .or_else(|| graphs.iter().position(declares))
        {
            Some(i) => i,
            None => {
                let taken: Vec<String> = files.iter().map(|f| f.name.to_lowercase()).collect();
                let mut name = "groups.ttl".to_owned();
                let mut n = 2;
                while taken.contains(&name) {
                    name = format!("groups_{n}.ttl");
                    n += 1;
                }
                files.push(SetFile {
                    name,
                    text: String::new(),
                });
                graphs.push(Graph::new());
                changed.push(true);
                graphs.len() - 1
            }
        };
        if graphs[at].triples_for_subject(&iri).next().is_none() {
            let (_, from) = layers.read()?;
            let mut copied: Vec<Triple> = from
                .triples_for_subject(&iri)
                .map(|t| t.into_owned())
                .collect();
            if copied.is_empty() {
                // The vocabulary's own groups (`tts:Group-Attributes`), which generated shapes name.
                let vocabulary = parse(shapes::VOCABULARY).unwrap_or_default();
                copied = vocabulary
                    .triples_for_subject(&iri)
                    .map(|t| t.into_owned())
                    .collect();
            }
            for t in &copied {
                graphs[at].insert(t);
            }
        }
        let g = &mut graphs[at];
        g.insert(&kind);
        let label = NamedNode::new_unchecked(rdfs::LABEL.as_str());
        if let Some(value) = spec.get("label") {
            let lang = spec["lang"].as_str().filter(|l| !l.is_empty());
            let old: Vec<Triple> = g
                .triples_for_subject(&iri)
                .filter(|t| t.predicate == label.as_ref())
                .filter(|t| matches!(t.object, TermRef::Literal(l) if same_language(l.language(), lang)))
                .map(|t| t.into_owned())
                .collect();
            for t in &old {
                g.remove(t);
            }
            match value {
                Value::Null => {}
                Value::String(text) if !text.trim().is_empty() => {
                    let literal = match lang {
                        Some(l) => Literal::new_language_tagged_literal(text.trim(), l)
                            .map_err(|e| bad(&format!("lang {l}: {e}")))?,
                        None => Literal::new_simple_literal(text.trim()),
                    };
                    g.insert(&Triple::new(iri.clone(), label.clone(), literal));
                }
                Value::String(_) => {}
                _ => return Err(bad("a group's label is a text")),
            }
        }
        if let Some(value) = spec.get("order") {
            let old: Vec<Triple> = g
                .triples_for_subject(&iri)
                .filter(|t| t.predicate == sh("order").as_ref())
                .map(|t| t.into_owned())
                .collect();
            for t in &old {
                g.remove(t);
            }
            match value {
                Value::Null => {}
                Value::Number(n) => {
                    // A decimal's lexical form has no exponent: f64's Display writes none.
                    let literal = match (n.as_i64(), n.as_f64()) {
                        (Some(i), _) => Literal::new_typed_literal(i.to_string(), xsd::INTEGER),
                        (None, Some(f)) if f.is_finite() => {
                            Literal::new_typed_literal(format!("{f}"), xsd::DECIMAL)
                        }
                        _ => return Err(bad("a group's order is a finite number")),
                    };
                    g.insert(&Triple::new(iri.clone(), sh("order"), literal));
                }
                _ => return Err(bad("a group's order is a number")),
            }
        }
        changed[at] = true;
    }
    // Node shapes and property shapes made or deleted (#1229), before the changes that set
    // what they hold.
    super::structure::apply(
        body,
        &mut files,
        &mut graphs,
        &mut changed,
        &mut under_own,
        &|| active(state, entry, params, &view, None).map(|a| below_own(&a)),
    )?;
    for c in &changes {
        let node: NamedOrBlankNode = c.shape.clone().into();
        let at = match graphs
            .iter()
            .position(|g| g.triples_for_subject(&node).next().is_some())
        {
            Some(i) => i,
            None => {
                let (_, below) = layers.read()?;
                refine_from(below, &c.shape, &mut files, &mut graphs, &mut changed)?
            }
        };
        change_in(&mut graphs[at], c, &mut layers)?;
        changed[at] = true;
    }
    if let Some(set) = body["set"].as_object() {
        set_settings(set, &mut files, &mut graphs, &mut changed)?;
    }
    for (i, f) in files.iter_mut().enumerate() {
        if changed[i] {
            f.text = shapes::to_turtle(&graphs[i]);
        }
    }
    // A file a deletion left empty goes (#1229).
    let removed: Vec<String> = files
        .iter()
        .enumerate()
        .filter(|(i, _)| changed[*i] && graphs[*i].is_empty())
        .map(|(_, f)| f.name.clone())
        .collect();
    files.retain(|f| !removed.contains(&f.name));
    files.sort_by(|a, b| a.name.cmp(&b.name));
    shapes::load(&files).map_err(|e| invalid(&e))?;
    let names: Vec<&str> = files
        .iter()
        .filter(|f| {
            graphs
                .iter()
                .zip(&changed)
                .any(|(g, c)| *c && shapes::to_turtle(g) == f.text)
        })
        .map(|f| f.name.as_str())
        .collect();
    if dry {
        // With `all=true`, every file of the set as it would be: what a preview of the map
        // (`POST /{ds}/tiles/preview`) takes in place of the own set.
        let all = matches!(params.get("all"), Some("" | "true" | "1"));
        let texts: Map<String, Value> = files
            .iter()
            .filter(|f| all || names.contains(&f.name.as_str()))
            .map(|f| (f.name.clone(), json!(f.text)))
            .collect();
        let mut answer = json!({ "changed": names, "files": texts });
        if !removed.is_empty() {
            answer["removed"] = json!(removed);
        }
        return Ok(answer);
    }
    let change = super::history::Change::new("edit", by).with_note(body["note"].as_str());
    let version = write_version(folder, &files, None, change)?;
    let mut answer = json!({ "version": version, "changed": names });
    if !removed.is_empty() {
        answer["removed"] = json!(removed);
    }
    Ok(answer)
}
