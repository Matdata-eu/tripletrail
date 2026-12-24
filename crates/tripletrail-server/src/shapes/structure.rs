//! Node shapes and property shapes made or deleted by `POST …/shapes/edit` (#1229), as the
//! Shapes page's Diagram does: `"shapes": [{"iri", "targetClass"?, "name"?, "lang"?}]` makes a
//! node shape in a file of its own, `{"iri", "delete": true}` deletes one of the own set;
//! `"properties": [{"shape", "path", "datatype" | "class" | "node", "name"?, "lang"?}]` adds a
//! property shape to a node shape (one of a lower layer gets a refining shape first), and
//! `{"shape", "path", "delete": true}` deletes one of the own set. They are made before the
//! body's `changes`, which can then set what they hold.

use super::SetFile;
use super::edit::{copy_shape, free_name, refine_from, sh};
use crate::HttpError;
use serde_json::Value;
use tripletrail::oxigraph::model::vocab::rdf;
use tripletrail::oxigraph::model::{
    BlankNode, Graph, Literal, NamedNode, NamedOrBlankNode, Term, TermRef, Triple,
};

/// Whether the body makes or deletes a shape.
pub(crate) fn any(body: &Value) -> bool {
    ["shapes", "properties"]
        .iter()
        .any(|k| body[k].as_array().is_some_and(|a| !a.is_empty()))
}

fn bad(m: String) -> HttpError {
    HttpError::bad_request(format!("edit: {m}"))
}

fn iri(v: &Value, key: &str, what: &str) -> Result<Option<NamedNode>, HttpError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => NamedNode::new(s)
            .map(Some)
            .map_err(|e| bad(format!("{what}: {key} {s}: {e}"))),
        Some(_) => Err(bad(format!("{what}: {key} is an IRI"))),
    }
}

/// The `name`, in its `lang` when it has one; a `lang` that is no language tag answers 400.
fn name_of(v: &Value) -> Result<Option<Literal>, HttpError> {
    let Some(text) = v["name"].as_str().map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    match v["lang"].as_str().filter(|l| !l.is_empty()) {
        Some(lang) => Literal::new_language_tagged_literal(text, lang)
            .map(Some)
            .map_err(|e| bad(format!("lang {lang}: {e}"))),
        None => Ok(Some(Literal::new_simple_literal(text))),
    }
}

/// The property shape of `shape` in `g` whose `sh:path` is `path`.
fn property(g: &Graph, shape: &NamedOrBlankNode, path: &NamedNode) -> Option<NamedOrBlankNode> {
    g.objects_for_subject_predicate(shape, &sh("property"))
        .filter_map(|t| match t {
            TermRef::NamedNode(n) => Some(NamedOrBlankNode::from(n.into_owned())),
            TermRef::BlankNode(b) => Some(NamedOrBlankNode::from(b.into_owned())),
            _ => None,
        })
        .find(|p| {
            g.object_for_subject_predicate(p, &sh("path"))
                == Some(TermRef::NamedNode(path.as_ref()))
        })
}

/// The triples of the property shape that `v` (`{"path", "datatype" | "class" | "node", "name"?,
/// "lang"?}`) adds to `shape`.
fn made(v: &Value, shape: &NamedNode, path: &NamedNode) -> Result<Vec<Triple>, HttpError> {
    let mut kinds = Vec::new();
    for k in ["datatype", "class", "node"] {
        if let Some(n) = iri(v, k, "properties")? {
            kinds.push((k, n));
        }
    }
    if kinds.len() > 1 {
        return Err(bad(format!(
            "properties: {} takes one of datatype, class or node",
            path.as_str()
        )));
    }
    let p = BlankNode::default();
    let mut out = vec![
        Triple::new(shape.clone(), sh("property"), p.clone()),
        Triple::new(p.clone(), sh("path"), path.clone()),
    ];
    out.extend(
        kinds
            .into_iter()
            .map(|(k, n)| Triple::new(p.clone(), sh(k), n)),
    );
    out.extend(name_of(v)?.map(|name| Triple::new(p, sh("name"), name)));
    Ok(out)
}

/// Adds the property shape `v` names to `shape`, which a graph of the data holds as `g` (#1647).
pub(super) fn add_in(g: &mut Graph, shape: &NamedNode, v: &Value) -> Result<(), HttpError> {
    if iri(v, "shape", "properties")?.as_ref() != Some(shape) {
        return Err(bad(format!(
            "each property names the shape {}",
            shape.as_str()
        )));
    }
    if v.get("delete").is_some_and(|d| *d != Value::Bool(false)) {
        return Err(bad(
            "a property shape in the data is not deleted here: write the data".into(),
        ));
    }
    let path =
        iri(v, "path", "properties")?.ok_or_else(|| bad("each property has a path".into()))?;
    if property(g, &shape.clone().into(), &path).is_some() {
        return Err(HttpError(
            409,
            format!(
                "Node shape {} has a property shape for {} already",
                shape.as_str(),
                path.as_str()
            ),
        ));
    }
    g.extend(made(v, shape, &path)?);
    Ok(())
}

/// Removes `node` and what it reaches (blank nodes, its property shapes) from `g`.
fn remove(g: &mut Graph, node: &NamedOrBlankNode) {
    let mut reached = Graph::new();
    copy_shape(g, &mut reached, node.as_ref());
    for t in &reached {
        g.remove(t);
    }
}

/// The layers below, read by `load` the first time.
fn lower_of<'a>(
    lower: &'a mut Option<Graph>,
    load: &dyn Fn() -> Result<Graph, HttpError>,
) -> Result<&'a Graph, HttpError> {
    match lower {
        Some(g) => Ok(g),
        None => Ok(lower.insert(load()?)),
    }
}

/// The node shapes and property shapes of the body made or deleted in the own set's `graphs`
/// (`files`, `changed` alongside). `lower` holds the layers below once `load` has read them.
pub(crate) fn apply(
    body: &Value,
    files: &mut Vec<SetFile>,
    graphs: &mut Vec<Graph>,
    changed: &mut Vec<bool>,
    lower: &mut Option<Graph>,
    load: &dyn Fn() -> Result<Graph, HttpError>,
) -> Result<(), HttpError> {
    let empty = Vec::new();
    for v in body["shapes"].as_array().unwrap_or(&empty) {
        let shape = iri(v, "iri", "shapes")?.ok_or_else(|| bad("each shape has an iri".into()))?;
        let s = shape.as_str();
        let node: NamedOrBlankNode = shape.clone().into();
        let at = graphs
            .iter()
            .position(|g| g.triples_for_subject(&node).next().is_some());
        let lower_has = lower_of(lower, load)?
            .triples_for_subject(&node)
            .next()
            .is_some();
        if v["delete"] == Value::Bool(true) {
            let (Some(at), false) = (at, lower_has) else {
                return Err(if lower_has {
                    HttpError(
                        409,
                        format!(
                            "{s} comes from the generated shapes or the pack (the own set only refines it): hide it from the readers instead"
                        ),
                    )
                } else {
                    HttpError(404, format!("No node shape {s}"))
                });
            };
            remove(&mut graphs[at], &node);
            // Links to it from the set's other shapes stay: the set's check names them.
            changed[at] = true;
            continue;
        }
        if at.is_some() || lower_has {
            return Err(HttpError(409, format!("Node shape {s} exists already")));
        }
        let mut g = Graph::new();
        g.insert(&Triple::new(shape.clone(), rdf::TYPE, sh("NodeShape")));
        if let Some(class) = iri(v, "targetClass", "shapes")? {
            g.insert(&Triple::new(shape.clone(), sh("targetClass"), class));
        }
        if let Some(name) = name_of(v)? {
            g.insert(&Triple::new(shape.clone(), sh("name"), name));
        }
        let tail = shape
            .as_str()
            .rsplit(['/', '#', ':'])
            .next()
            .filter(|t| !t.is_empty())
            .unwrap_or("shape");
        let stem: String = tail
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(80)
            .collect();
        files.push(SetFile {
            name: free_name(files, &format!("{stem}.ttl")),
            text: String::new(),
        });
        graphs.push(g);
        changed.push(true);
    }
    for v in body["properties"].as_array().unwrap_or(&empty) {
        let shape = iri(v, "shape", "properties")?
            .ok_or_else(|| bad("each property names its node shape as shape".into()))?;
        let path =
            iri(v, "path", "properties")?.ok_or_else(|| bad("each property has a path".into()))?;
        let (s, p) = (shape.as_str(), path.as_str());
        let node: NamedOrBlankNode = shape.clone().into();
        let at = graphs
            .iter()
            .position(|g| g.triples_for_subject(&node).next().is_some());
        let here = at.and_then(|i| property(&graphs[i], &node, &path).map(|p| (i, p)));
        let from = lower_of(lower, load)?;
        let lower_has = property(from, &node, &path).is_some();
        if v["delete"] == Value::Bool(true) {
            let (Some((at, p)), false) = (here, lower_has) else {
                return Err(if lower_has {
                    HttpError(
                        409,
                        format!(
                            "{s} › {p} comes from the generated shapes or the pack (the own set only refines it): hide it from the readers instead"
                        ),
                    )
                } else {
                    HttpError(404, format!("Node shape {s} has no property shape for {p}"))
                });
            };
            let g = &mut graphs[at];
            g.remove(&Triple::new(
                shape.clone(),
                sh("property"),
                Term::from(p.clone()),
            ));
            remove(g, &p);
            changed[at] = true;
            continue;
        }
        if here.is_some() || lower_has {
            return Err(HttpError(
                409,
                format!("Node shape {s} has a property shape for {p} already"),
            ));
        }
        let made = made(v, &shape, &path)?;
        let at = match at {
            Some(i) => i,
            None => refine_from(from, &shape, files, graphs, changed)?,
        };
        graphs[at].extend(made);
        changed[at] = true;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn below() -> Result<Graph, HttpError> {
        let mut g = Graph::new();
        let s = NamedNode::new_unchecked("urn:low");
        g.insert(&Triple::new(s.clone(), rdf::TYPE, sh("NodeShape")));
        let p = BlankNode::default();
        g.insert(&Triple::new(s, sh("property"), p.clone()));
        g.insert(&Triple::new(
            p,
            sh("path"),
            NamedNode::new_unchecked("https://x#low"),
        ));
        Ok(g)
    }

    #[test]
    fn made_then_deleted() {
        let (mut files, mut graphs, mut changed, mut lower) =
            (Vec::new(), Vec::new(), Vec::new(), None);
        let body = json!({
            "shapes": [{"iri": "https://x#SignalShape", "targetClass": "https://x#Signal", "name": "Signal"}],
            "properties": [
                {"shape": "https://x#SignalShape", "path": "https://x#on", "node": "urn:low"},
                {"shape": "urn:low", "path": "https://x#owner", "class": "https://x#Org"}
            ]
        });
        apply(
            &body,
            &mut files,
            &mut graphs,
            &mut changed,
            &mut lower,
            &below,
        )
        .unwrap();
        // The new shape's file, and a refining shape for the one below.
        assert_eq!(
            files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            ["SignalShape.ttl", "low.ttl"]
        );
        let signal: NamedOrBlankNode = NamedNode::new_unchecked("https://x#SignalShape").into();
        assert!(
            property(
                &graphs[0],
                &signal,
                &NamedNode::new_unchecked("https://x#on")
            )
            .is_some()
        );
        let low: NamedOrBlankNode = NamedNode::new_unchecked("urn:low").into();
        assert!(
            property(
                &graphs[1],
                &low,
                &NamedNode::new_unchecked("https://x#owner")
            )
            .is_some()
        );
        // Made twice, or deleting what comes from below: refused.
        let again = json!({"shapes": [{"iri": "https://x#SignalShape"}]});
        assert_eq!(
            apply(
                &again,
                &mut files,
                &mut graphs,
                &mut changed,
                &mut lower,
                &below
            )
            .unwrap_err()
            .0,
            409
        );
        let from_below =
            json!({"properties": [{"shape": "urn:low", "path": "https://x#low", "delete": true}]});
        assert_eq!(
            apply(
                &from_below,
                &mut files,
                &mut graphs,
                &mut changed,
                &mut lower,
                &below
            )
            .unwrap_err()
            .0,
            409
        );
        let two = json!({"properties": [{"shape": "urn:low", "path": "https://x#x", "datatype": "https://x#d", "class": "https://x#c"}]});
        assert_eq!(
            apply(
                &two,
                &mut files,
                &mut graphs,
                &mut changed,
                &mut lower,
                &below
            )
            .unwrap_err()
            .0,
            400
        );
        // Deleted: the property, then the whole shape, which leaves its file empty.
        let gone = json!({
            "properties": [{"shape": "urn:low", "path": "https://x#owner", "delete": true}],
            "shapes": [{"iri": "https://x#SignalShape", "delete": true}]
        });
        apply(
            &gone,
            &mut files,
            &mut graphs,
            &mut changed,
            &mut lower,
            &below,
        )
        .unwrap();
        assert!(graphs[0].is_empty());
        assert!(
            property(
                &graphs[1],
                &low,
                &NamedNode::new_unchecked("https://x#owner")
            )
            .is_none()
        );
        // A shape the own set refines comes from below: deleting it is refused too.
        let refined = json!({"shapes": [{"iri": "urn:low", "delete": true}]});
        assert_eq!(
            apply(
                &refined,
                &mut files,
                &mut graphs,
                &mut changed,
                &mut lower,
                &below
            )
            .unwrap_err()
            .0,
            409
        );
        let bad_lang = json!({"shapes": [{"iri": "urn:x", "name": "X", "lang": "not a tag"}]});
        assert_eq!(
            apply(
                &bad_lang,
                &mut files,
                &mut graphs,
                &mut changed,
                &mut lower,
                &below
            )
            .unwrap_err()
            .0,
            400
        );
        let missing = json!({"shapes": [{"iri": "urn:none", "delete": true}]});
        assert_eq!(
            apply(
                &missing,
                &mut files,
                &mut graphs,
                &mut changed,
                &mut lower,
                &below
            )
            .unwrap_err()
            .0,
            404
        );
    }
}
