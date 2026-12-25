//! `GET …/shapes/diagram` (#1106): the dataset's node shapes as a class diagram, the model the
//! Shapes page's Diagram draws. JSON by default: per node shape its name, classes, layer,
//! instances, the shapes of its direct superclasses (`rdfs:subClassOf` in the data or the
//! shapes, among the shapes' classes), its attributes and its links to other node shapes, each
//! with a multiplicity. `format=mermaid` answers the same model as a Mermaid `classDiagram`;
//! `layer=` (generated, pack, own; comma-separated) keeps those layers only. The page's
//! `shapes-diagram.js` builds the same model and text from the outline and the draft.

use crate::admin::Entry;
use crate::{HttpError, Params, State, View};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use tripletrail::oxigraph::model::NamedNode;

/// The text after the last `/`, `#` or `:` of an IRI.
fn tail(iri: &str) -> &str {
    iri.rsplit(['/', '#', ':']).next().unwrap_or(iri)
}

/// A shape's name as the page shows it: its label or name, else the last part of its IRI, so that
/// several shapes of one class have different names (#2089). A generated shape's IRI is made from
/// its class, whose name it gets, as does a shape without an IRI.
fn title(s: &Value) -> String {
    let named = |k: &str| s[k].as_str().filter(|t| !t.is_empty()).map(str::to_owned);
    let iri = s["iri"].as_str().unwrap_or("");
    let own_name = !iri.is_empty() && !iri.starts_with("urn:tripletrail:shape:");
    named("label")
        .or_else(|| named("name"))
        .or_else(|| match s["classes"][0].as_str() {
            Some(class) if !own_name => Some(tail(class).to_owned()),
            _ => None,
        })
        .unwrap_or_else(|| tail(iri).to_owned())
}

/// `min..max`, or one number when they are the same; `*` for no maximum.
fn multiplicity(c: &Value) -> String {
    let min = c["minCount"].as_u64().unwrap_or(0);
    match c["maxCount"].as_u64() {
        Some(max) if max == min => max.to_string(),
        Some(max) => format!("{min}..{max}"),
        None => format!("{min}..*"),
    }
}

/// The diagram's model of the outline's node shapes in `layers` (all when empty), with the
/// direct superclasses' shapes from `parents` (class → its direct superclasses among them).
pub(crate) fn model(
    outline: &Value,
    layers: &[String],
    parents: &HashMap<String, Vec<String>>,
) -> Value {
    let shapes: Vec<&Value> = outline["shapes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| layers.is_empty() || layers.iter().any(|l| s["layer"] == l.as_str()))
        .collect();
    let by_class = |c: &str| {
        shapes
            .iter()
            .find(|s| {
                s["classes"]
                    .as_array()
                    .is_some_and(|cs| cs.iter().any(|x| x == c))
            })
            .and_then(|s| s["iri"].as_str())
    };
    let by_iri = |i: &str| {
        shapes
            .iter()
            .find(|s| s["iri"] == i)
            .and_then(|s| s["iri"].as_str())
    };
    let list: Vec<Value> = shapes
        .iter()
        .map(|s| {
            let mut ups: Vec<&str> = s["classes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .flat_map(|c| parents.get(c).into_iter().flatten())
                .filter_map(|p| by_class(p))
                .filter(|p| s["iri"] != *p)
                .collect();
            ups.dedup();
            let mut attributes = Vec::new();
            let mut links = Vec::new();
            for p in s["properties"].as_array().into_iter().flatten() {
                let c = &p["constraints"];
                let path = p["path"].as_str().unwrap_or("");
                let name = p["name"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| tail(path));
                let class = p["class"].as_str().or(c["class"].as_str());
                let target = c["node"]
                    .as_str()
                    .and_then(by_iri)
                    .or_else(|| class.and_then(by_class));
                let m = multiplicity(c);
                if let Some(t) = target {
                    links.push(
                        json!({ "path": path, "name": name, "target": t, "multiplicity": m }),
                    );
                } else {
                    let kind = c["datatype"]
                        .as_str()
                        .or(p["datatype"].as_str())
                        .or(class)
                        .or(c["nodeKind"].as_str())
                        .map(tail)
                        .unwrap_or("");
                    attributes.push(
                        json!({ "path": path, "name": name, "kind": kind, "multiplicity": m }),
                    );
                }
            }
            json!({
                "iri": s["iri"], "name": title(s), "classes": s["classes"], "layer": s["layer"],
                "instances": s["instances"], "parents": ups,
                "attributes": attributes, "links": links,
            })
        })
        .collect();
    json!({ "shapes": list })
}

/// A Mermaid class name: letters, digits and `_` only, not starting with a digit.
fn mermaid_name(text: &str) -> String {
    let s: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        format!("C{s}")
    } else {
        s
    }
}

/// The model as a Mermaid `classDiagram`: one class per shape (a name used twice gets `_2`…),
/// its attributes, the inheritance arrows and the links, labelled with property and multiplicity.
pub(crate) fn mermaid(model: &Value) -> String {
    let shapes = model["shapes"].as_array().cloned().unwrap_or_default();
    let mut names: HashMap<&str, String> = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    for s in &shapes {
        let base = mermaid_name(s["name"].as_str().unwrap_or(""));
        let mut name = base.clone();
        let mut n = 2;
        while !used.insert(name.clone()) {
            name = format!("{base}_{n}");
            n += 1;
        }
        names.insert(s["iri"].as_str().unwrap_or(""), name);
    }
    let name_of = |iri: &Value| names.get(iri.as_str().unwrap_or("")).cloned();
    let mut out = String::from("classDiagram\n");
    for s in &shapes {
        let Some(name) = name_of(&s["iri"]) else {
            continue;
        };
        let _ = writeln!(out, "  class {name} {{");
        for a in s["attributes"].as_array().into_iter().flatten() {
            let kind = mermaid_name(a["kind"].as_str().unwrap_or(""));
            let kind = if a["kind"].as_str().unwrap_or("").is_empty() {
                String::new()
            } else {
                kind + " "
            };
            let _ = writeln!(
                out,
                "    +{kind}{} [{}]",
                mermaid_name(a["name"].as_str().unwrap_or("")),
                a["multiplicity"].as_str().unwrap_or("")
            );
        }
        out.push_str("  }\n");
    }
    for s in &shapes {
        let Some(name) = name_of(&s["iri"]) else {
            continue;
        };
        for p in s["parents"].as_array().into_iter().flatten() {
            if let Some(up) = name_of(p) {
                let _ = writeln!(out, "  {up} <|-- {name}");
            }
        }
        for l in s["links"].as_array().into_iter().flatten() {
            if let Some(to) = name_of(&l["target"]) {
                let _ = writeln!(
                    out,
                    "  {name} --> \"{}\" {to} : {}",
                    l["multiplicity"].as_str().unwrap_or(""),
                    mermaid_name(l["name"].as_str().unwrap_or(""))
                );
            }
        }
    }
    out
}

/// Per class of the shapes, its direct superclasses among them: from `ogc::more_specific`,
/// which gives each class the shown classes below it, transitively.
fn direct_parents(below: &HashMap<NamedNode, Vec<NamedNode>>) -> HashMap<String, Vec<String>> {
    // Per class, every shown class above it.
    let mut above: HashMap<&NamedNode, Vec<&NamedNode>> = HashMap::new();
    for (up, downs) in below {
        for d in downs.iter().filter(|d| *d != up) {
            above.entry(d).or_default().push(up);
        }
    }
    let is_below = |a: &NamedNode, b: &NamedNode| below.get(b).is_some_and(|l| l.contains(a));
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (class, ups) in above {
        // The nearest: no other class above `class` lies between it and this one.
        let mut near: Vec<String> = ups
            .iter()
            .filter(|p| {
                !ups.iter()
                    .any(|q| q != *p && is_below(q, p) && !is_below(p, q))
            })
            .map(|p| p.as_str().to_owned())
            .collect();
        near.sort();
        out.insert(class.as_str().to_owned(), near);
    }
    out
}

/// `GET …/shapes/diagram`.
pub(crate) fn answer(
    state: &State,
    entry: &Entry,
    folder: Option<&Path>,
    params: &Params,
) -> Result<(Value, bool), HttpError> {
    let (outline, all) = super::edit::outline_and_shapes(state, entry, folder, params)?;
    let classes: Vec<NamedNode> = outline["shapes"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|s| s["classes"].as_array().cloned().unwrap_or_default())
        .filter_map(|c| c.as_str().and_then(|c| NamedNode::new(c).ok()))
        .collect();
    let timeout = crate::limits::Limits::of(state, &entry.name).timeout(None);
    let below = crate::ogc::more_specific(entry, &View::default(), &all, &classes, timeout)?;
    let layers: Vec<String> = params
        .get("layer")
        .map(|l| {
            l.split(',')
                .map(|x| x.trim().to_owned())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let mermaid = match params.get("format") {
        None | Some("json" | "application/json") => false,
        Some("mermaid" | "text/vnd.mermaid") => true,
        Some(other) => {
            return Err(HttpError(
                400,
                format!("Unknown format {other}: json or mermaid"),
            ));
        }
    };
    Ok((model(&outline, &layers, &direct_parents(&below)), mermaid))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline() -> Value {
        json!({ "shapes": [
            { "iri": "urn:a", "name": "Asset", "classes": ["https://x#Asset"], "layer": "pack",
              "properties": [{ "path": "https://x#name", "name": "name",
                "constraints": { "datatype": "http://www.w3.org/2001/XMLSchema#string", "minCount": 1, "maxCount": 1 } }] },
            { "iri": "urn:s", "name": "Signal", "classes": ["https://x#Signal"], "layer": "own",
              "properties": [
                { "path": "https://x#onTrack", "name": "onTrack", "constraints": { "class": "https://x#Track", "minCount": 1 } },
                { "path": "https://x#height", "name": "height", "constraints": { "datatype": "http://www.w3.org/2001/XMLSchema#decimal", "maxCount": 1 } }] },
            { "iri": "urn:t", "name": "Track", "classes": ["https://x#Track"], "layer": "generated", "properties": [] },
        ] })
    }

    #[test]
    fn the_model_and_its_mermaid() {
        let parents = HashMap::from([(
            "https://x#Signal".to_owned(),
            vec!["https://x#Asset".to_owned()],
        )]);
        let m = model(&outline(), &[], &parents);
        assert_eq!(m["shapes"][1]["parents"], json!(["urn:a"]));
        assert_eq!(m["shapes"][1]["links"][0]["target"], "urn:t");
        assert_eq!(
            mermaid(&m),
            "classDiagram\n  class Asset {\n    +string name [1]\n  }\n  class Signal {\n    +decimal height [0..1]\n  }\n  class Track {\n  }\n  Asset <|-- Signal\n  Signal --> \"1..*\" Track : onTrack\n"
        );
        // Without the generated layer, the link to Track is an attribute.
        let m = model(&outline(), &["pack".to_owned(), "own".to_owned()], &parents);
        assert_eq!(m["shapes"].as_array().unwrap().len(), 2);
        assert_eq!(m["shapes"][1]["attributes"][0]["kind"], "Track");
    }

    #[test]
    fn the_nearest_superclass_only() {
        let n = |s: &str| NamedNode::new_unchecked(s);
        // C below B below A: C's direct parent is B.
        let below = HashMap::from([
            (n("urn:A"), vec![n("urn:B"), n("urn:C")]),
            (n("urn:B"), vec![n("urn:C")]),
        ]);
        let p = direct_parents(&below);
        assert_eq!(p["urn:C"], vec!["urn:B".to_owned()]);
        assert_eq!(p["urn:B"], vec!["urn:A".to_owned()]);
    }
}
