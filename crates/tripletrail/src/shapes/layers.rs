//! Shape sets as files, their checks, and layers: a higher set overrides a lower one's node
//! shapes by IRI.

use super::{
    Reader, TTS, VOCABULARY, is_plain, is_plain_constraint, node_shapes, sh, subject_of, to_turtle,
    tts,
};
use oxigraph::io::{RdfFormat, RdfParser};
use oxigraph::model::dataset::CanonicalizationAlgorithm;
use oxigraph::model::vocab::{rdf, rdfs, xsd};
use oxigraph::model::{
    BlankNode, Graph, NamedNode, NamedOrBlankNode, NamedOrBlankNodeRef, TermRef, Triple, TripleRef,
};
use spargebra::algebra::{AggregateExpression, Expression, GraphPattern, OrderExpression};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use tripletrail_spatial::BUILT_IN_SERVICES;

/// A file of a shape set: its name (`signal.ttl`) and its Turtle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetFile {
    pub name: String,
    pub text: String,
}

/// Copies the triples of `subject` and of the blank nodes it reaches.
fn copy_all(
    from: &Graph,
    out: &mut Graph,
    subject: NamedOrBlankNodeRef<'_>,
    copied: &mut HashSet<NamedOrBlankNode>,
) {
    if !copied.insert(subject.into_owned()) {
        return;
    }
    for t in from.triples_for_subject(subject) {
        out.insert(t);
        if let TermRef::BlankNode(b) = t.object {
            copy_all(from, out, b.into(), copied);
        }
    }
}

/// `all` (the layers overlaid) with the generated node shapes hidden from the readers that a
/// higher set names with `tts:hidesGenerated` (#92), and from `also` (the dataset's setting
/// to show only classes with shapes, #1481, names every reader): a pack or the dataset's own
/// set that shows only its own classes on the map. A generated shape stays when its class is
/// declared above it: a higher set overrides it by its IRI, or has a node shape that targets
/// its class (`sh:targetClass`, or is the class as an `sh:NodeShape`), whatever that shape's
/// IRI and annotations (DR 0019 point 6).
pub fn hide_generated(
    all: &Graph,
    generated: &Graph,
    uppers: &[&Graph],
    also: &[NamedNode],
) -> Graph {
    let hides = tts("hidesGenerated");
    let mut readers: Vec<NamedNode> = uppers
        .iter()
        .flat_map(|g| g.triples_for_predicate(&hides))
        .filter_map(|t| match t.object {
            TermRef::NamedNode(n) => Some(n.into_owned()),
            _ => None,
        })
        .chain(also.iter().cloned())
        .collect();
    readers.sort_unstable();
    readers.dedup();
    if readers.is_empty() {
        return all.clone();
    }
    let target = sh("targetClass");
    // The classes declared above the generated layer: the targets of their node shapes, and a
    // node shape that is a class itself (SHACL's implicit class target).
    let declared: HashSet<NamedNode> = uppers
        .iter()
        .flat_map(|g| {
            node_shapes(g).into_iter().flat_map(|n| {
                let own = match &n {
                    NamedOrBlankNode::NamedNode(c) => Some(c.clone()),
                    NamedOrBlankNode::BlankNode(_) => None,
                };
                g.objects_for_subject_predicate(&n, &target)
                    .filter_map(|c| match c {
                        TermRef::NamedNode(c) => Some(c.into_owned()),
                        _ => None,
                    })
                    .chain(own)
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut out = all.clone();
    let hidden = tts("hiddenFrom");
    for node in node_shapes(generated) {
        let touched = uppers
            .iter()
            .any(|g| g.triples_for_subject(&node).next().is_some())
            || generated
                .objects_for_subject_predicate(&node, &target)
                .any(|c| matches!(c, TermRef::NamedNode(c) if declared.contains(&c.into_owned())));
        // Gone when a higher set replaced it by class.
        if touched || all.triples_for_subject(&node).next().is_none() {
            continue;
        }
        for reader in &readers {
            out.insert(TripleRef::new(&node, &hidden, reader));
        }
    }
    out
}

/// `all` with each node shape of a higher set that says `tts:mostSpecificOnly true` (#448)
/// marked with it too, as the collections read it: they are made from the layers overlaid, in
/// which a node shape no longer says which set it came from.
pub fn mark_most_specific(all: &Graph, uppers: &[&Graph]) -> Graph {
    let only = tts("mostSpecificOnly");
    let target = sh("targetClass");
    let mut out = all.clone();
    let yes = oxigraph::model::Literal::from(true);
    for set in uppers {
        let on = set.triples_for_predicate(&only).any(|t| is_true(t.object));
        if !on {
            continue;
        }
        for node in node_shapes(set) {
            if all.object_for_subject_predicate(&node, &target).is_some() {
                out.insert(TripleRef::new(&node, &only, &yes));
            }
        }
    }
    out
}

/// Whether a boolean setting's value is true (`true` or `1`).
fn is_true(term: TermRef<'_>) -> bool {
    matches!(term, TermRef::Literal(l) if l.value() == "true" || l.value() == "1")
}

/// The key of the data-quality facet [`add_quality`] gives.
pub const QUALITY_KEY: &str = "quality";

/// `all` with a data-quality facet on each node shape, when a higher set names the named
/// graph that holds a stored SHACL validation report with `tts:qualityReport` (#92), or
/// several, one per validated graph for instance, which count together (#562): key
/// [`QUALITY_KEY`], computed on the map (`tts:select`) as the worst severity of the reports'
/// results about the feature, `violation`, `warning` or `info`, else `ok`. Its counts, filters
/// and colours work as any facet's, and its key is the same on every collection, so a map of
/// several shares it. A node shape that has a facet of that key keeps its own.
pub fn add_quality(all: &Graph, uppers: &[&Graph]) -> Graph {
    let report = tts("qualityReport");
    // Every report graph named, one per validated graph for instance (#562), in order.
    let mut graphs: Vec<NamedNode> = uppers
        .iter()
        .flat_map(|g| g.triples_for_predicate(&report))
        .filter_map(|t| match t.object {
            TermRef::NamedNode(n) => Some(n.into_owned()),
            _ => None,
        })
        .collect();
    graphs.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    graphs.dedup();
    // One graph is named in the test; several are the values of a variable.
    let (values, graph) = match graphs.as_slice() {
        [] => return all.clone(),
        [one] => (String::new(), one.to_string()),
        several => {
            let names: Vec<String> = several.iter().map(ToString::to_string).collect();
            (
                format!("VALUES ?report {{ {} }} ", names.join(" ")),
                "?report".to_owned(),
            )
        }
    };
    let shacl = "http://www.w3.org/ns/shacl#";
    let exists = |severity: &str| {
        format!(
            "EXISTS {{ {values}GRAPH {graph} {{ ?r <{shacl}focusNode> $this ; <{shacl}resultSeverity> <{shacl}{severity}> }} }}"
        )
    };
    let select = format!(
        "BIND(IF({}, \"violation\", IF({}, \"warning\", IF({}, \"info\", \"ok\"))) AS ?value)",
        exists("Violation"),
        exists("Warning"),
        exists("Info")
    );
    let (property, key, target) = (sh("property"), tts("key"), sh("targetClass"));
    let mut out = all.clone();
    // A plain constraint shape joins its class's other node shape (#658), which gets the
    // facet: one of its own would make it a class of its own for the readers.
    let nodes = node_shapes(all);
    let plain: HashSet<&NamedOrBlankNode> = nodes
        .iter()
        .filter(|n| super::is_plain_constraint(all, n.as_ref()))
        .collect();
    let hosted: HashSet<oxigraph::model::Term> = nodes
        .iter()
        .filter(|n| !plain.contains(n))
        .flat_map(|n| all.objects_for_subject_predicate(n, &target))
        .map(TermRef::into_owned)
        .collect();
    let joins = |n: &NamedOrBlankNode| {
        plain.contains(n)
            && all
                .objects_for_subject_predicate(n, &target)
                .all(|c| hosted.contains(&c.into_owned()))
    };
    for node in &nodes {
        if all.object_for_subject_predicate(node, &target).is_none() || joins(node) {
            continue;
        }
        let node = node.clone();
        let has = all
            .objects_for_subject_predicate(&node, &property)
            .filter_map(subject_of)
            .any(|p| {
                matches!(all.object_for_subject_predicate(p, &key),
                    Some(TermRef::Literal(l)) if l.value() == QUALITY_KEY)
            });
        if has {
            continue;
        }
        let p = oxigraph::model::BlankNode::default();
        out.insert(TripleRef::new(&node, &property, &p));
        // A path of its own, which no data has: the value is computed.
        let path = NamedNode::new_unchecked("urn:tripletrail:quality");
        out.insert(TripleRef::new(&p, &sh("path"), &path));
        let text = |v: &str| oxigraph::model::Literal::new_simple_literal(v);
        out.insert(TripleRef::new(&p, &key, &text(QUALITY_KEY)));
        out.insert(TripleRef::new(&p, &sh("name"), &text("Data quality")));
        out.insert(TripleRef::new(&p, &tts("facet"), &tts("Facet-Values")));
        out.insert(TripleRef::new(&p, &tts("onlyFor"), &Reader::Map.iri()));
        out.insert(TripleRef::new(&p, &tts("select"), &text(&select)));
    }
    out
}

/// `all` with the facets of parts rolled up to their parent (#248): a node shape with
/// `tts:rollsUpTo [ sh:path P ; sh:class C ]` gives each node shape that targets `C` its
/// facets (`tts:facet`, read through a path) that the parent lacks by key, read through the
/// inverse of `P`, for the map only. A parent then matches a filter on such a facet when one
/// of its parts matches, counts once per value of its parts, and is coloured by the highest of
/// its parts' numbers, as RINF Atlas rolls a section of line up from its running tracks. A
/// facet computed by `tts:select`, or hidden from the map, stays with the part.
pub fn add_rollups(all: &Graph) -> Graph {
    let rolls = tts("rollsUpTo");
    let mut ups: Vec<(NamedOrBlankNode, NamedOrBlankNode)> = all
        .triples_for_predicate(&rolls)
        .filter_map(|t| Some((t.subject.into_owned(), subject_of(t.object)?.into_owned())))
        .collect();
    if ups.is_empty() {
        return all.clone();
    }
    // When two parts have a facet of the same key, the first part's is rolled up, with its
    // `sh:order`: so the parts go in an order of their own, not the graph's, which changes
    // from one load of the shapes to the next (#503: a section of line's `lineCategory` came
    // from its running tracks or its tracks, order 820 or 680, by the server start).
    ups.sort_by_cached_key(|(part, up)| {
        (
            stable_name(all, part.as_ref()),
            stable_name(all, up.as_ref()),
        )
    });
    let (property, path, class, target, key) = (
        sh("property"),
        sh("path"),
        sh("class"),
        sh("targetClass"),
        tts("key"),
    );
    let map = Reader::Map.iri();
    let (hidden, only, facet, select) = (
        tts("hiddenFrom"),
        tts("onlyFor"),
        tts("facet"),
        tts("select"),
    );
    // A property shape's key, as the readers take it: `tts:key`, else its path's local name.
    let key_of = |p: NamedOrBlankNodeRef<'_>| -> Option<String> {
        match all.object_for_subject_predicate(p, &key) {
            Some(TermRef::Literal(l)) => Some(l.value().to_owned()),
            _ => match all.object_for_subject_predicate(p, &path)? {
                TermRef::NamedNode(n) => Some(super::local_name(n.as_str()).to_owned()),
                _ => None,
            },
        }
    };
    let for_map = |p: NamedOrBlankNodeRef<'_>| {
        !all.objects_for_subject_predicate(p, &hidden)
            .any(|r| r == map.as_ref().into())
            && all
                .objects_for_subject_predicate(p, &only)
                .all(|r| r == map.as_ref().into())
    };
    let mut out = all.clone();
    for (part, up) in ups {
        let (Some(up_path), Some(TermRef::NamedNode(parent))) = (
            all.object_for_subject_predicate(&up, &path),
            all.object_for_subject_predicate(&up, &class),
        ) else {
            continue;
        };
        let parents: Vec<NamedOrBlankNode> = all
            .subjects_for_predicate_object(&target, parent)
            .map(NamedOrBlankNodeRef::into_owned)
            .filter(|n| *n != part)
            .collect();
        let mut facets: Vec<(String, NamedOrBlankNodeRef<'_>)> = all
            .objects_for_subject_predicate(&part, &property)
            .filter_map(subject_of)
            .filter(|p| {
                all.object_for_subject_predicate(*p, &facet).is_some()
                    && all.object_for_subject_predicate(*p, &select).is_none()
                    && all.object_for_subject_predicate(*p, &path).is_some()
                    && for_map(*p)
            })
            .filter_map(|p| Some((key_of(p)?, p)))
            .collect();
        facets.sort_by(|a, b| a.0.cmp(&b.0));
        for node in parents {
            let mut has: HashSet<String> = out
                .objects_for_subject_predicate(&node, &property)
                .filter_map(subject_of)
                .filter_map(|p| match out.object_for_subject_predicate(p, &key) {
                    Some(TermRef::Literal(l)) => Some(l.value().to_owned()),
                    _ => match out.object_for_subject_predicate(p, &path)? {
                        TermRef::NamedNode(n) => Some(super::local_name(n.as_str()).to_owned()),
                        _ => None,
                    },
                })
                .collect();
            for (k, p) in &facets {
                if !has.insert(k.clone()) {
                    continue;
                }
                let Some(part_path) = all.object_for_subject_predicate(*p, &path) else {
                    continue;
                };
                let rolled = oxigraph::model::BlankNode::default();
                out.insert(TripleRef::new(&node, &property, &rolled));
                // ( [ sh:inversePath P ] part_path ): from the parent to its parts' values.
                let inverse = oxigraph::model::BlankNode::default();
                out.insert(TripleRef::new(&inverse, &sh("inversePath"), up_path));
                let (first, second) = (
                    oxigraph::model::BlankNode::default(),
                    oxigraph::model::BlankNode::default(),
                );
                out.insert(TripleRef::new(&first, rdf::FIRST, &inverse));
                out.insert(TripleRef::new(&first, rdf::REST, &second));
                out.insert(TripleRef::new(&second, rdf::FIRST, part_path));
                out.insert(TripleRef::new(&second, rdf::REST, rdf::NIL));
                out.insert(TripleRef::new(&rolled, &path, &first));
                let text = oxigraph::model::Literal::new_simple_literal;
                out.insert(TripleRef::new(&rolled, &key, &text(k.as_str())));
                out.insert(TripleRef::new(&rolled, &tts("onlyFor"), &map));
                out.insert(TripleRef::new(&rolled, &tts("rolledUpFrom"), &part));
                for copied in [
                    facet.clone(),
                    sh("name"),
                    sh("datatype"),
                    sh("order"),
                    tts("colorClasses"),
                    NamedNode::new_unchecked("http://qudt.org/schema/qudt/hasUnit"),
                ] {
                    if let Some(v) = all.object_for_subject_predicate(*p, &copied) {
                        out.insert(TripleRef::new(&rolled, &copied, v));
                    }
                }
            }
        }
    }
    out
}

/// A name for a shape that is the same on every load of the shapes: its IRI, or for a blank
/// node what is said about it, in order, with the blank nodes it refers to written the same way.
fn stable_name(graph: &Graph, node: NamedOrBlankNodeRef<'_>) -> String {
    fn write(graph: &Graph, node: NamedOrBlankNodeRef<'_>, depth: usize, out: &mut String) {
        match node {
            NamedOrBlankNodeRef::NamedNode(n) => out.push_str(&n.to_string()),
            NamedOrBlankNodeRef::BlankNode(_) if depth == 0 => out.push_str("[]"),
            NamedOrBlankNodeRef::BlankNode(_) => {
                let mut said: Vec<String> = graph
                    .triples_for_subject(node)
                    .map(|t| {
                        let mut s = t.predicate.to_string();
                        s.push(' ');
                        match subject_of(t.object) {
                            Some(o) => write(graph, o, depth - 1, &mut s),
                            None => s.push_str(&t.object.to_string()),
                        }
                        s
                    })
                    .collect();
                said.sort();
                out.push('[');
                out.push_str(&said.join(" ; "));
                out.push(']');
            }
        }
    }
    let mut out = String::new();
    write(graph, node, 8, &mut out);
    out
}

/// How a node shape of a lower set is met by an upper set (see [`overlay`]).
struct Meeting {
    /// The lower node shape.
    node: NamedOrBlankNode,
    /// Its target classes.
    classes: Vec<NamedNode>,
    /// The upper set says something about its IRI.
    by_iri: bool,
    /// Its every class is the target of a reader shape of the upper set.
    by_class: bool,
    /// The upper shape that refines it (`tts:refines`).
    refiner: Option<NamedOrBlankNode>,
    /// With `by_class`, the upper shapes for its classes.
    replacing: Vec<NamedOrBlankNode>,
}

/// Whether node shape `node` of `set` refines the shapes below it: it says `tts:refines true`,
/// or its only `tts:` annotation puts it in profiles (#1419), which chooses where its class
/// shows and nothing else, so the lower shape keeps its geometry and properties.
fn is_refining(set: &Graph, node: NamedOrBlankNodeRef<'_>) -> bool {
    let in_profile = tts("inProfile");
    let mut annotations = set
        .triples_for_subject(node)
        .filter(|t| t.predicate.as_str().starts_with(TTS))
        .peekable();
    (annotations.peek().is_some() && annotations.all(|t| t.predicate == in_profile.as_ref()))
        || set
            .object_for_subject_predicate(node, &tts("refines"))
            .is_some_and(|v| matches!(v, TermRef::Literal(l) if l.value() == "true"))
}

/// Whether node shape `node` of `set` only says something about its class (a label path, a
/// colour, a key), without property shapes or a geometry of its own: it adds that to the shape
/// below of its class, as a class would otherwise lose every property by a word about it
/// (#2252). Not one for some readers only, nor one that says itself whether it refines.
fn is_annotating(set: &Graph, node: NamedOrBlankNodeRef<'_>) -> bool {
    let has = |p: NamedNode| set.object_for_subject_predicate(node, &p).is_some();
    set.triples_for_subject(node)
        .any(|t| t.predicate.as_str().starts_with(TTS))
        && !["geometry", "onlyFor", "refines"]
            .iter()
            .any(|p| has(tts(p)))
        && !has(sh("property"))
}

/// The classes that node shape `node` of `set` targets.
fn target_classes(set: &Graph, node: NamedOrBlankNodeRef<'_>) -> Vec<NamedNode> {
    set.objects_for_subject_predicate(node, &sh("targetClass"))
        .filter_map(|c| match c {
            TermRef::NamedNode(c) => Some(c.into_owned()),
            _ => None,
        })
        .collect()
}

/// `upper` with each shape that refines the lower shapes of several classes (#1916) said once
/// per class: as a refinement of each of those lower shapes, under its IRI. Merged into the
/// one shape, the classes would be one class to the readers, with the properties of all. What
/// `upper` says about a lower shape itself stays. The key and the names of the shape are its
/// own, and its node-level checks stay with it. `None` when `upper` has no such shape.
fn per_class(lower: &Graph, upper: &Graph) -> Option<Graph> {
    let (property, path, refines) = (sh("property"), sh("path"), tts("refines"));
    let own_only = [tts("refines"), tts("key"), tts("instances"), tts("inSet")];
    let words = [sh("order"), sh("description")];
    let mut shared: Vec<(NamedOrBlankNode, Vec<NamedNode>)> = node_shapes(upper)
        .into_iter()
        .filter(|n| {
            (is_refining(upper, n.as_ref()) || is_annotating(upper, n.as_ref()))
                && lower.triples_for_subject(n).next().is_none()
        })
        .map(|n| {
            let classes = target_classes(upper, n.as_ref());
            (n, classes)
        })
        .filter(|(_, classes)| classes.len() > 1)
        .collect();
    if shared.is_empty() {
        return None;
    }
    shared.sort_by_cached_key(|(n, _)| n.to_string());
    let below = node_shapes(lower);
    let mut out = upper.clone();
    for (node, classes) in &shared {
        for host in &below {
            if !matches!(host, NamedOrBlankNode::NamedNode(_))
                || !target_classes(lower, host.as_ref())
                    .iter()
                    .any(|c| classes.contains(c))
            {
                continue;
            }
            let said = out.triples_for_subject(host).next().is_some();
            if said && !is_refining(&out, host.as_ref()) {
                continue;
            }
            let has: HashSet<NamedNode> = out
                .triples_for_subject(host)
                .map(|t| t.predicate.into_owned())
                .collect();
            let paths: HashSet<oxigraph::model::Term> = out
                .objects_for_subject_predicate(host, &property)
                .filter_map(subject_of)
                .filter_map(|p| out.object_for_subject_predicate(p, &path))
                .map(TermRef::into_owned)
                .collect();
            out.insert(TripleRef::new(
                host,
                &refines,
                &oxigraph::model::Literal::from(true),
            ));
            for t in upper.triples_for_subject(node) {
                let predicate = t.predicate.into_owned();
                let give = if predicate == property {
                    subject_of(t.object)
                        .and_then(|p| upper.object_for_subject_predicate(p, &path))
                        .is_none_or(|p| !paths.contains(&p.into_owned()))
                } else {
                    !has.contains(&predicate)
                        && !own_only.contains(&predicate)
                        && (!is_plain(t.predicate) || words.contains(&predicate))
                };
                if give {
                    out.insert(TripleRef::new(host, t.predicate, t.object));
                }
            }
        }
    }
    Some(out)
}

fn meetings(lower: &Graph, upper: &Graph) -> Vec<Meeting> {
    let (target, only) = (sh("targetClass"), tts("onlyFor"));
    // One that only annotates its class and is not a new version of a lower shape refines too.
    let is_refining = |node: NamedOrBlankNodeRef<'_>| {
        is_refining(upper, node)
            || (is_annotating(upper, node) && lower.triples_for_subject(node).next().is_none())
    };
    // The classes `upper` has a shape for, and those shapes. A refining shape (`tts:refines`)
    // replaces none: it changes the lower shape of its IRI, or else those of its classes.
    let mut targeted: HashMap<NamedNode, Vec<NamedOrBlankNode>> = HashMap::new();
    let mut refined: HashMap<NamedNode, NamedOrBlankNode> = HashMap::new();
    for node in node_shapes(upper) {
        if is_refining(node.as_ref()) {
            let classes = target_classes(upper, node.as_ref());
            // One for several classes refines the shape of each under its IRI (`per_class`).
            if classes.len() == 1 && lower.triples_for_subject(&node).next().is_none() {
                for class in classes {
                    refined.entry(class).or_insert_with(|| node.clone());
                }
            }
            continue;
        }
        // Only a shape written for the readers: one with an `tts:` annotation, and for all of
        // them. A plain SHACL constraint shape for a class adds to its generated shape.
        let for_readers = upper
            .triples_for_subject(&node)
            .any(|t| t.predicate.as_str().starts_with(TTS));
        if !for_readers || upper.object_for_subject_predicate(&node, &only).is_some() {
            continue;
        }
        for class in upper.objects_for_subject_predicate(&node, &target) {
            if let TermRef::NamedNode(class) = class {
                targeted
                    .entry(class.into_owned())
                    .or_default()
                    .push(node.clone());
            }
        }
    }
    let mut out = Vec::new();
    for node in node_shapes(lower) {
        if !matches!(node, NamedOrBlankNode::NamedNode(_)) {
            continue;
        }
        let classes: Vec<NamedNode> = lower
            .objects_for_subject_predicate(&node, &target)
            .filter_map(|c| match c {
                TermRef::NamedNode(c) => Some(c.into_owned()),
                _ => None,
            })
            .collect();
        let by_iri = upper.triples_for_subject(&node).next().is_some();
        let by_class = !classes.is_empty() && classes.iter().all(|c| targeted.contains_key(c));
        // The shape that refines this one: of its IRI, or else one for its class that has no
        // lower shape of its own IRI.
        let refiner = if by_iri {
            is_refining(node.as_ref()).then(|| node.clone())
        } else if by_class {
            None
        } else {
            classes.iter().find_map(|c| refined.get(c).cloned())
        };
        if !(by_iri || by_class || refiner.is_some()) {
            continue;
        }
        let mut replacing: Vec<NamedOrBlankNode> = Vec::new();
        if by_class {
            for c in &classes {
                for heir in &targeted[c] {
                    if !replacing.contains(heir) {
                        replacing.push(heir.clone());
                    }
                }
            }
        }
        out.push(Meeting {
            node,
            classes,
            by_iri,
            by_class,
            refiner,
            replacing,
        });
    }
    out
}

/// What a generated property shape says of the values the profile found: its value list, its
/// counts, and whether all of them are inferred. It describes the data as it is, so no copy in
/// a set of the dataset's own holds it (see [`keep_profile`]).
pub fn profiled_predicates() -> [NamedNode; 4] {
    [sh("in"), sh("minCount"), sh("maxCount"), tts("inferred")]
}

/// `all` (the layers overlaid on `generated`) with the profile a generated property keeps for
/// the readers (#1186, #1196): a property shape that a node shape of a higher set puts in place
/// of a generated one of the same `sh:path`, under the generated node shape's IRI (refining it
/// with `tts:refines`, or a customised copy of it), takes the generated one's `sh:in`,
/// `sh:minCount`, `sh:maxCount` and `tts:inferred` where it has none of its own. The shapes editor and
/// customising leave those out of what they write, as they only describe the data the profile
/// was made of; the readers still need them (one value or a list, a choice list), and as the
/// generated shapes are made again from the data, they hold for it.
pub fn keep_profile(all: &Graph, generated: &Graph) -> Graph {
    let (property, path) = (sh("property"), sh("path"));
    let mut out = all.clone();
    let mut copied = HashSet::new();
    for t in generated.triples_for_predicate(&property) {
        let (node, Some(lower)) = (t.subject, subject_of(t.object)) else {
            continue;
        };
        let Some(p) = generated.object_for_subject_predicate(lower, &path) else {
            continue;
        };
        let Some(upper) = all
            .objects_for_subject_predicate(node, &property)
            .filter_map(subject_of)
            .find(|q| all.object_for_subject_predicate(*q, &path) == Some(p))
        else {
            continue;
        };
        for c in profiled_predicates() {
            if all.object_for_subject_predicate(upper, &c).is_some() {
                continue;
            }
            if let Some(v) = generated.object_for_subject_predicate(lower, &c) {
                out.insert(TripleRef::new(upper, &c, v));
                if let TermRef::BlankNode(b) = v {
                    copy_all(generated, &mut out, b.into(), &mut copied);
                }
            }
        }
    }
    out
}

/// `all` (the layers of `uppers` overlaid on `generated`) with what the plain constraint shapes
/// say to a reader said by the classes' own shapes (#1736, #1778), for the readers that list
/// classes: [`super::project`] joins a plain shape's checks to the other node shapes of its
/// classes, and this gives those its words.
///
/// The name and description of a plain shape go to the other node shapes of its class, when it is
/// the only one that names that class (#2227); those of its properties to the property shape of
/// the same path of each other node shape of its classes. So do the settings of a plain shape that a
/// higher set refines, which is how the Shapes page changes a shape: the refined shape would
/// otherwise count as one written for the readers, and be a class of its own beside its target
/// classes. It is left as plain as it was.
///
/// What a class's own shape says itself stays; only what the generator wrote gives way.
pub fn lend(all: &Graph, generated: &Graph, uppers: &[&Graph]) -> Graph {
    let (property, path, target) = (sh("property"), sh("path"), sh("targetClass"));
    let hidden = tts("hiddenFrom");
    let own_only = [tts("refines"), tts("key"), tts("instances"), tts("inSet")];
    let properties = |node: &NamedOrBlankNode| -> Vec<NamedOrBlankNode> {
        all.objects_for_subject_predicate(node, &property)
            .filter_map(subject_of)
            .map(NamedOrBlankNodeRef::into_owned)
            .collect()
    };
    let classes = |node: &NamedOrBlankNode| -> Vec<NamedNode> {
        all.objects_for_subject_predicate(node, &target)
            .filter_map(|c| match c {
                TermRef::NamedNode(c) => Some(c.into_owned()),
                _ => None,
            })
            .collect()
    };
    // A plain shape of a layer that a higher one refines, or only puts in profiles; or a shape
    // that refines those of several classes (#1916), which `overlay` had each of them say.
    let refined = |node: &NamedOrBlankNode| {
        (uppers.iter().any(|g| is_plain_constraint(g, node.as_ref())) || classes(node).len() > 1)
            && (all.contains(TripleRef::new(
                node,
                &tts("refines"),
                &oxigraph::model::Literal::from(true),
            )) || all
                .triples_for_subject(node)
                .all(|t| is_plain(t.predicate) || t.predicate == tts("inProfile").as_ref()))
    };
    let mut hosts: HashMap<NamedNode, Vec<NamedOrBlankNode>> = HashMap::new();
    let mut lenders = Vec::new();
    for node in node_shapes(all) {
        let plain = is_plain_constraint(all, node.as_ref());
        if plain || refined(&node) {
            lenders.push((node, plain));
        } else {
            for class in classes(&node) {
                hosts.entry(class).or_default().push(node.clone());
            }
        }
    }
    let mut out = all.clone();
    // Gives `to` the values that `from` has of `predicate`, unless it says something itself.
    let give =
        |out: &mut Graph, from: &NamedOrBlankNode, to: &NamedOrBlankNode, predicate: &NamedNode| {
            let values = |g: &Graph, s: &NamedOrBlankNode| -> HashSet<oxigraph::model::Term> {
                g.objects_for_subject_predicate(s, predicate)
                    .map(TermRef::into_owned)
                    .collect()
            };
            let (given, has) = (values(all, from), values(out, to));
            if given.is_empty() {
                return;
            }
            if *predicate != hidden {
                // What this shape gave it in a lower set gives way to what it says now.
                if !has.is_empty()
                    && has != values(generated, to)
                    && !uppers.iter().any(|g| values(g, from) == has)
                {
                    return;
                }
                for v in &has {
                    out.remove(TripleRef::new(to, predicate, v));
                }
            }
            for v in &given {
                out.insert(TripleRef::new(to, predicate, v));
            }
        };
    let settings = |s: &NamedOrBlankNode| -> HashSet<NamedNode> {
        all.triples_for_subject(s)
            .filter(|t| !is_plain(t.predicate))
            .map(|t| t.predicate.into_owned())
            .collect()
    };
    lenders.sort_by_cached_key(|(n, _)| n.to_string());
    let words = [
        rdfs::LABEL.into_owned(),
        sh("name"),
        NamedNode::new_unchecked("http://www.w3.org/2004/02/skos/core#prefLabel"),
    ];
    // How many shapes would name each class: one of several checks does not (#2227).
    let mut naming: HashMap<NamedNode, usize> = HashMap::new();
    let named = |node: &NamedOrBlankNode| {
        words
            .iter()
            .any(|w| all.object_for_subject_predicate(node, w).is_some())
    };
    for (node, _) in lenders.iter().filter(|(n, _)| named(n)) {
        for class in classes(node) {
            *naming.entry(class).or_default() += 1;
        }
    }
    for (node, plain) in &lenders {
        let classes = classes(node);
        // A class that has no other node shape is this shape's.
        if !classes.iter().all(|c| hosts.contains_key(c)) {
            continue;
        }
        let mut of_classes: Vec<&NamedOrBlankNode> = Vec::new();
        for h in classes.iter().flat_map(|c| &hosts[c]) {
            if !of_classes.contains(&h) {
                of_classes.push(h);
            }
        }
        if let [class] = classes.as_slice()
            && naming.get(class) == Some(&1)
        {
            for h in &of_classes {
                for predicate in words.iter().chain([&sh("description")]) {
                    give(&mut out, node, h, predicate);
                }
            }
        }
        if !plain {
            for predicate in settings(node) {
                if !own_only.contains(&predicate) {
                    for h in &of_classes {
                        give(&mut out, node, h, &predicate);
                    }
                }
                let values: Vec<Triple> = out
                    .triples_for_subject(node)
                    .filter(|t| t.predicate == predicate.as_ref())
                    .map(TripleRef::into_owned)
                    .collect();
                for t in &values {
                    out.remove(t);
                }
            }
        }
        for p in properties(node) {
            let settings = settings(&p);
            let p_path = all.object_for_subject_predicate(&p, &path);
            for h in &of_classes {
                let twin = properties(h).into_iter().find(|q| {
                    *q != p
                        && p_path.is_some()
                        && all.object_for_subject_predicate(q, &path) == p_path
                });
                match twin {
                    Some(twin) => {
                        for predicate in [sh("name"), sh("description")].iter().chain(&settings) {
                            give(&mut out, &p, &twin, predicate);
                        }
                    }
                    // The class's data has no such property: this shape's stands in for it.
                    None if !settings.is_empty() => {
                        out.insert(TripleRef::new(*h, &property, &p));
                    }
                    None => {}
                }
            }
            // Its checks stay with the plain shape, without the settings.
            if !settings.is_empty() {
                let check = BlankNode::default();
                for t in all.triples_for_subject(&p) {
                    if is_plain(t.predicate) {
                        out.insert(TripleRef::new(&check, t.predicate, t.object));
                    }
                }
                out.remove(TripleRef::new(node, &property, &p));
                out.insert(TripleRef::new(node, &property, &check));
            }
        }
    }
    out
}

/// `all` with the label path (`tts:labelPath`) of each class that no written shape gives one,
/// from the nearest superclass whose written shape does (#2253): a model that names every
/// object with a property of its top class says so once. What the generator found in a class's
/// data gives way to it, and what a shape of the class itself says stays.
pub fn inherit_labels(all: &Graph, uppers: &[&Graph]) -> Graph {
    let (label, target) = (tts("labelPath"), sh("targetClass"));
    if uppers
        .iter()
        .all(|g| g.triples_for_predicate(&label).next().is_none())
    {
        return all.clone();
    }
    let off = oxigraph::model::Literal::from(true);
    let mut of_class: HashMap<NamedNode, oxigraph::model::Term> = HashMap::new();
    let mut without: Vec<(NamedOrBlankNode, Vec<NamedNode>)> = Vec::new();
    for node in node_shapes(all) {
        let mut classes: Vec<NamedNode> = all
            .objects_for_subject_predicate(&node, &target)
            .filter_map(|c| match c {
                TermRef::NamedNode(c) => Some(c.into_owned()),
                _ => None,
            })
            .collect();
        classes.sort_unstable();
        let written = uppers
            .iter()
            .any(|g| g.object_for_subject_predicate(&node, &label).is_some());
        let path = all.object_for_subject_predicate(&node, &label);
        match path.filter(|_| written) {
            Some(path) => {
                if !all.contains(TripleRef::new(&node, &sh("deactivated"), &off)) {
                    for class in classes {
                        of_class.entry(class).or_insert_with(|| path.into_owned());
                    }
                }
            }
            // A plain constraint shape says nothing to a reader.
            None if !is_plain_constraint(all, node.as_ref()) => without.push((node, classes)),
            None => {}
        }
    }
    let nearest = |classes: Vec<NamedNode>| -> Option<oxigraph::model::Term> {
        let mut seen: HashSet<NamedNode> = classes.iter().cloned().collect();
        let mut level = classes;
        while !level.is_empty() {
            if let Some(path) = level.iter().find_map(|c| of_class.get(c)) {
                return Some(path.clone());
            }
            let mut above: Vec<NamedNode> = level
                .iter()
                .flat_map(|c| all.objects_for_subject_predicate(c, rdfs::SUB_CLASS_OF))
                .filter_map(|c| match c {
                    TermRef::NamedNode(c) => Some(c.into_owned()),
                    _ => None,
                })
                .filter(|c| seen.insert(c.clone()))
                .collect();
            above.sort_unstable();
            level = above;
        }
        None
    };
    let mut out = all.clone();
    for (node, classes) in without {
        if let Some(path) = nearest(classes) {
            let old: Vec<_> = all
                .objects_for_subject_predicate(&node, &label)
                .map(TermRef::into_owned)
                .collect();
            for o in &old {
                out.remove(TripleRef::new(&node, &label, o));
            }
            out.insert(TripleRef::new(&node, &label, &path));
        }
    }
    out
}

/// `upper` on top of `lower`: a node shape of `lower` that `upper` says anything about is
/// replaced, with its property shapes, by `upper`'s, and so is one whose every target class
/// is the target of a node shape of `upper` written for the readers (with an `tts:`
/// annotation, and no `tts:onlyFor`), whatever its IRI; the rest of `lower` stays. A replacing shape without `tts:instances` takes the
/// replaced one's, so that readers still know how many instances the class has.
///
/// A node shape of `upper` with `tts:refines true` changes the node shape of the same IRI in
/// `lower` instead: its settings replace those `lower` gives (by predicate), its property
/// shapes replace those of `lower` with the same `sh:path`, and the rest of `lower`'s shape
/// stays, so properties added to the data later still show.
pub fn overlay(lower: &Graph, upper: &Graph) -> Graph {
    let split = per_class(lower, upper);
    let upper = split.as_ref().unwrap_or(upper);
    let (property, instances) = (sh("property"), tts("instances"));
    let path = sh("path");
    let mut dropped: HashSet<NamedOrBlankNode> = HashSet::new();
    let mut counts = Vec::new();
    // What a refining shape keeps of a shape below: (the refining shape, the lower shape's
    // (predicate, object) pairs, its property shapes).
    #[allow(clippy::type_complexity)]
    let mut kept: Vec<(
        NamedOrBlankNode,
        Vec<(NamedNode, oxigraph::model::Term)>,
        Vec<NamedOrBlankNode>,
    )> = Vec::new();
    for Meeting {
        node,
        classes,
        by_iri,
        by_class,
        refiner,
        replacing,
    } in meetings(lower, upper)
    {
        if let Some(n) = lower.object_for_subject_predicate(&node, &instances) {
            let mut heirs: Vec<NamedOrBlankNode> = Vec::new();
            if by_iri {
                heirs.push(node.clone());
            }
            if by_class && classes.len() == 1 {
                heirs.extend(replacing.iter().cloned());
            }
            if let Some(r) = &refiner
                && !by_iri
            {
                heirs.push(r.clone());
            }
            for heir in heirs {
                counts.push((heir, n.into_owned()));
            }
        }
        if let Some(r) = refiner {
            let set: HashSet<NamedNode> = upper
                .triples_for_subject(&r)
                .map(|t| t.predicate.into_owned())
                .collect();
            let paths: HashSet<oxigraph::model::Term> = upper
                .objects_for_subject_predicate(&r, &property)
                .filter_map(subject_of)
                .filter_map(|p| upper.object_for_subject_predicate(p, &path))
                .map(TermRef::into_owned)
                .collect();
            let triples = lower
                .triples_for_subject(&node)
                .filter(|t| {
                    // The count goes to its heir as for a replaced shape.
                    t.predicate != property.as_ref()
                        && t.predicate != instances.as_ref()
                        && !set.contains(&t.predicate.into_owned())
                })
                .map(|t| (t.predicate.into_owned(), t.object.into_owned()))
                .collect();
            let properties = lower
                .objects_for_subject_predicate(&node, &property)
                .filter_map(subject_of)
                .filter(|p| {
                    upper.triples_for_subject(*p).next().is_none()
                        && lower
                            .object_for_subject_predicate(*p, &path)
                            .is_none_or(|q| !paths.contains(&q.into_owned()))
                })
                .map(NamedOrBlankNodeRef::into_owned)
                .collect();
            kept.push((r, triples, properties));
        }
        for p in lower.objects_for_subject_predicate(&node, &property) {
            if let Some(p) = subject_of(p) {
                dropped.insert(p.into_owned());
            }
        }
        dropped.insert(node);
    }
    let mut out = upper.clone();
    for (heir, n) in counts {
        if out
            .object_for_subject_predicate(&heir, &instances)
            .is_none()
        {
            out.insert(TripleRef::new(&heir, &instances, &n));
        }
    }
    let mut copied = HashSet::new();
    for (node, triples, properties) in kept {
        for (p, o) in &triples {
            out.insert(TripleRef::new(&node, p, o));
            if let TermRef::BlankNode(b) = o.as_ref() {
                copy_all(lower, &mut out, b.into(), &mut copied);
            }
        }
        for p in properties {
            out.insert(TripleRef::new(&node, &property, &p));
            copy_all(lower, &mut out, p.as_ref(), &mut copied);
        }
    }
    for t in lower.iter() {
        if matches!(t.subject, NamedOrBlankNodeRef::NamedNode(_))
            && !dropped.contains(&t.subject.into_owned())
        {
            copy_all(lower, &mut out, t.subject, &mut copied);
        }
    }
    // A property group that `upper` declares too (#1137): its label and order, by predicate,
    // are `upper`'s.
    let group = sh("PropertyGroup");
    for g in upper.subjects_for_predicate_object(rdf::TYPE, &group) {
        let set: HashSet<NamedNode> = upper
            .triples_for_subject(g)
            .map(|t| t.predicate.into_owned())
            .collect();
        let below: Vec<Triple> = lower
            .triples_for_subject(g)
            .filter(|t| set.contains(&t.predicate.into_owned()))
            .filter(|t| !upper.contains(*t))
            .map(TripleRef::into_owned)
            .collect();
        for t in &below {
            out.remove(t);
        }
    }
    out
}

/// How a shape of a higher set meets a pack shape: by its IRI (`iri`), by refining it
/// (`refines`, by IRI or by class), or by replacing it for its classes (`class`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Override {
    /// The shape of the higher set, as in Turtle (`<iri>`, or "a blank node").
    pub shape: String,
    /// The pack's node shape it meets.
    pub pack_shape: NamedNode,
    pub how: &'static str,
}

/// What installing a pack release would do (#148): see [`upgrade`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Upgrade {
    /// Named node shapes of the new release that the installed one does not have.
    pub added: Vec<NamedNode>,
    /// Named node shapes of the installed release that the new one drops.
    pub removed: Vec<NamedNode>,
    /// Named node shapes of both whose description differs.
    pub changed: Vec<NamedNode>,
    /// The higher set's shapes that meet a shape of the new release, and so go on changing it.
    pub overrides: Vec<Override>,
    /// The higher set's shapes that met a shape of the installed release and meet none of the
    /// new one: after the upgrade they stand alone (`pack_shape` is the installed one's).
    pub orphaned: Vec<Override>,
    /// Node shapes of the new release with a target class that has no instances in the data:
    /// (shape, class).
    pub no_data: Vec<(NamedNode, NamedNode)>,
}

fn overrides(pack: &Graph, own: &Graph) -> Vec<Override> {
    let mut out = Vec::new();
    for m in meetings(pack, own) {
        let NamedOrBlankNode::NamedNode(pack_shape) = &m.node else {
            continue;
        };
        let mut push = |shape: &NamedOrBlankNode, how: &'static str| {
            let o = Override {
                shape: name(shape.as_ref()),
                pack_shape: pack_shape.clone(),
                how,
            };
            if !out.contains(&o) {
                out.push(o);
            }
        };
        match &m.refiner {
            Some(r) => push(r, "refines"),
            None if m.by_iri => push(&m.node, "iri"),
            None => {}
        }
        if m.by_class && !m.by_iri {
            for heir in &m.replacing {
                push(heir, "class");
            }
        }
    }
    out.sort_by(|a, b| (&a.shape, a.pack_shape.as_str()).cmp(&(&b.shape, b.pack_shape.as_str())));
    out
}

/// The named node shapes of a set, with their descriptions (the shape's triples and those of
/// the blank nodes it reaches), canonical so that two can be compared.
fn descriptions(set: &Graph) -> HashMap<NamedNode, Graph> {
    node_shapes(set)
        .into_iter()
        .filter_map(|node| match node {
            NamedOrBlankNode::NamedNode(n) => {
                let mut description = Graph::new();
                copy_all(
                    set,
                    &mut description,
                    n.as_ref().into(),
                    &mut HashSet::new(),
                );
                // The properties too when they are named: they belong to the shape.
                for p in set.objects_for_subject_predicate(&n, &sh("property")) {
                    if let TermRef::NamedNode(p) = p {
                        copy_all(set, &mut description, p.into(), &mut HashSet::new());
                    }
                }
                description.canonicalize(CanonicalizationAlgorithm::Unstable);
                Some((n, description))
            }
            NamedOrBlankNode::BlankNode(_) => None,
        })
        .collect()
}

/// What installing the pack release `pack` would do to a dataset that has `installed` (none
/// for a first install) under its own set `own`: the shapes the release adds, drops and
/// changes, the own shapes that go on changing a pack shape and those that would stand alone,
/// and the release's shapes for classes of which `has_instances` finds none in the data.
/// Nothing is kept; the sets are as [`load`] gives them.
pub fn upgrade(
    installed: Option<&Graph>,
    pack: &Graph,
    own: &Graph,
    has_instances: &dyn Fn(&NamedNode) -> bool,
) -> Upgrade {
    let new = descriptions(pack);
    let old = installed.map(descriptions).unwrap_or_default();
    let sorted = |mut v: Vec<NamedNode>| {
        v.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        v
    };
    let added = sorted(
        new.keys()
            .filter(|n| !old.contains_key(*n))
            .cloned()
            .collect(),
    );
    let removed = sorted(
        old.keys()
            .filter(|n| !new.contains_key(*n))
            .cloned()
            .collect(),
    );
    let changed = sorted(
        new.iter()
            .filter(|(n, d)| old.get(*n).is_some_and(|o| o != *d))
            .map(|(n, _)| n.clone())
            .collect(),
    );
    let overrides = overrides(pack, own);
    let orphaned = match installed {
        Some(installed) => self::overrides(installed, own)
            .into_iter()
            .filter(|o| !overrides.iter().any(|n| n.shape == o.shape))
            .collect(),
        None => Vec::new(),
    };
    let target = sh("targetClass");
    let mut no_data = Vec::new();
    let mut asked: HashMap<NamedNode, bool> = HashMap::new();
    for node in new.keys() {
        for class in pack.objects_for_subject_predicate(node, &target) {
            if let TermRef::NamedNode(class) = class {
                let class = class.into_owned();
                let found = *asked
                    .entry(class.clone())
                    .or_insert_with(|| has_instances(&class));
                if !found {
                    no_data.push((node.clone(), class));
                }
            }
        }
    }
    no_data.sort_by(|a, b| (a.0.as_str(), a.1.as_str()).cmp(&(b.0.as_str(), b.1.as_str())));
    Upgrade {
        added,
        removed,
        changed,
        overrides,
        orphaned,
        no_data,
    }
}

/// The `tts:` terms the vocabulary defines.
fn defined() -> &'static HashSet<String> {
    static DEFINED: OnceLock<HashSet<String>> = OnceLock::new();
    DEFINED.get_or_init(|| {
        RdfParser::from_format(RdfFormat::Turtle)
            .for_slice(VOCABULARY.as_bytes())
            .filter_map(Result::ok)
            .filter_map(|q| match q.subject {
                NamedOrBlankNode::NamedNode(n) if n.as_str().starts_with(TTS) => {
                    Some(n.into_string())
                }
                _ => None,
            })
            .collect()
    })
}

fn name(node: NamedOrBlankNodeRef<'_>) -> String {
    match node {
        NamedOrBlankNodeRef::NamedNode(n) => format!("<{}>", n.as_str()),
        NamedOrBlankNodeRef::BlankNode(_) => "a blank node".to_owned(),
    }
}

/// A term as in Turtle, short.
fn short(term: TermRef<'_>) -> String {
    match term {
        TermRef::NamedNode(n) => match n.as_str().strip_prefix(TTS) {
            Some(local) => format!("tts:{local}"),
            None => format!("<{}>", n.as_str()),
        },
        TermRef::Literal(l) if l.datatype() == xsd::INTEGER || l.datatype() == xsd::BOOLEAN => {
            l.value().to_owned()
        }
        TermRef::Literal(l) => format!("{:?}", l.value()),
        other => other.to_string(),
    }
}

/// What is wrong with a shape set, if anything: `tts:` terms the vocabulary does not define,
/// readers that are none, malformed colours and zooms, keys used twice, property shapes
/// without exactly one `sh:path`, targets that are not IRIs, `tts:select` patterns that do
/// not parse, bind no `?value` or call a service other than TripleTrail's own.
pub fn check(graph: &Graph) -> Vec<String> {
    let mut errors = Vec::new();
    let defined = defined();
    let readers: HashSet<String> = Reader::ALL.iter().map(|r| r.iri().into_string()).collect();
    let select = tts("select");
    let hides = tts("hidesGenerated");
    let rolls = tts("rollsUpTo");
    let most_specific = tts("mostSpecificOnly");
    let merge = tts("mergeBelow");
    let (hidden, only, colour, zoom, target, path) = (
        tts("hiddenFrom"),
        tts("onlyFor"),
        tts("color"),
        tts("minZoom"),
        sh("targetClass"),
        sh("path"),
    );
    for t in graph.iter() {
        let p = t.predicate.as_str();
        if p.starts_with(TTS) && !defined.contains(p) {
            errors.push(format!(
                "{}: tts:{} is not in the vocabulary",
                name(t.subject),
                &p[TTS.len()..]
            ));
        }
        if let TermRef::NamedNode(o) = t.object
            && o.as_str().starts_with(TTS)
            && !defined.contains(o.as_str())
        {
            errors.push(format!(
                "{}: tts:{} is not in the vocabulary",
                name(t.subject),
                &o.as_str()[TTS.len()..]
            ));
        }
        if (t.predicate == hidden.as_ref()
            || t.predicate == only.as_ref()
            || t.predicate == hides.as_ref())
            && !matches!(t.object, TermRef::NamedNode(o) if readers.contains(o.as_str()))
        {
            errors.push(format!(
                "{}: {} is not a reader",
                name(t.subject),
                short(t.object)
            ));
        }
        if t.predicate == colour.as_ref() {
            let ok = matches!(t.object, TermRef::Literal(l)
                if l.value().len() == 7
                    && l.value().starts_with('#')
                    && l.value()[1..].chars().all(|c| c.is_ascii_hexdigit()));
            if !ok {
                errors.push(format!(
                    "{}: tts:color {} is not #rrggbb",
                    name(t.subject),
                    short(t.object)
                ));
            }
        }
        if t.predicate == zoom.as_ref() || t.predicate == merge.as_ref() {
            let ok = matches!(t.object, TermRef::Literal(l)
                if l.datatype() == xsd::INTEGER
                    && l.value().parse::<u8>().is_ok_and(|z| z <= 24));
            if !ok {
                errors.push(format!(
                    "{}: tts:{} {} is not an integer from 0 to 24",
                    name(t.subject),
                    &t.predicate.as_str()[TTS.len()..],
                    short(t.object)
                ));
            }
        }
        if t.predicate == select.as_ref() {
            let problem = match t.object {
                TermRef::Literal(l) => check_select(l.value()).err(),
                other => Some(format!("{} is not a string", short(other))),
            };
            if let Some(problem) = problem {
                // A property shape is mostly a blank node: named by its node shape and key.
                let owner = graph
                    .subjects_for_predicate_object(&sh("property"), t.subject)
                    .next();
                let key = match graph.object_for_subject_predicate(t.subject, &tts("key")) {
                    Some(TermRef::Literal(k)) => format!(" \"{}\"", k.value()),
                    _ => String::new(),
                };
                errors.push(match owner {
                    Some(node) => format!("{}: the facet{key}'s tts:select {problem}", name(node)),
                    None => format!("{}: tts:select {problem}", name(t.subject)),
                });
            }
        }
        if t.predicate == rolls.as_ref() {
            let ok = subject_of(t.object).is_some_and(|up| {
                graph.objects_for_subject_predicate(up, &path).count() == 1
                    && matches!(
                        graph.object_for_subject_predicate(up, &sh("class")),
                        Some(TermRef::NamedNode(_))
                    )
            });
            if !ok {
                errors.push(format!(
                    "{}: tts:rollsUpTo {} is not a node with one sh:path and an sh:class IRI",
                    name(t.subject),
                    short(t.object)
                ));
            }
        }
        if t.predicate == most_specific.as_ref() {
            let set = graph.contains(TripleRef::new(t.subject, rdf::TYPE, &tts("ShapeSet")));
            if !set {
                errors.push(format!(
                    "{}: tts:mostSpecificOnly goes on the tts:ShapeSet, for all of its node shapes",
                    name(t.subject)
                ));
            } else if !matches!(t.object, TermRef::Literal(l) if l.datatype() == xsd::BOOLEAN) {
                errors.push(format!(
                    "{}: tts:mostSpecificOnly {} is not true or false",
                    name(t.subject),
                    short(t.object)
                ));
            }
        }
        if t.predicate == target.as_ref() && !matches!(t.object, TermRef::NamedNode(_)) {
            errors.push(format!(
                "{}: sh:targetClass {} is not an IRI",
                name(t.subject),
                short(t.object)
            ));
        }
    }
    let key = tts("key");
    let key_of = |s: NamedOrBlankNodeRef<'_>| -> Option<String> {
        graph
            .object_for_subject_predicate(s, &key)
            .map(|k| match k {
                TermRef::Literal(l) => l.value().to_owned(),
                other => other.to_string(),
            })
    };
    let mut node_keys: HashMap<String, String> = HashMap::new();
    let property = sh("property");
    let viewer = NamedNode::new_unchecked("http://datashapes.org/dash#viewer");
    for node in node_shapes(graph) {
        if let Some(k) = key_of(node.as_ref())
            && let Some(other) = node_keys.insert(k.clone(), name(node.as_ref()))
        {
            errors.push(format!(
                "{}: tts:key \"{k}\" is also the key of {other}",
                name(node.as_ref())
            ));
        }
        let mut property_keys = HashSet::new();
        for p in graph.objects_for_subject_predicate(&node, &property) {
            let Some(p) = subject_of(p) else {
                errors.push(format!(
                    "{}: sh:property {} is not a shape",
                    name(node.as_ref()),
                    short(p)
                ));
                continue;
            };
            let paths = graph.objects_for_subject_predicate(p, &path).count();
            // Without a path: a row that only turns off another's key, or a widget that
            // reads no path of its own (rinf-describe's shapes have both).
            let pathless = paths == 0
                && (graph
                    .object_for_subject_predicate(p, &sh("deactivated"))
                    .is_some()
                    || graph.object_for_subject_predicate(p, &viewer).is_some());
            if paths != 1 && !pathless {
                errors.push(format!(
                    "{}: a property shape has {paths} sh:path, not one",
                    name(node.as_ref())
                ));
            }
            if let Some(k) = key_of(p)
                && !property_keys.insert(k.clone())
            {
                errors.push(format!(
                    "{}: two property shapes have tts:key \"{k}\"",
                    name(node.as_ref())
                ));
            }
        }
    }
    // A label pattern that is no regular expression would strip nothing, quietly (#260).
    for t in graph.triples_for_predicate(&tts("labelStrip")) {
        match t.object {
            TermRef::Literal(l) => {
                if let Err(e) = spareval::compile_own_pattern(l.value()) {
                    errors.push(format!(
                        "{}: tts:labelStrip is not a regular expression: {e}",
                        name(t.subject)
                    ));
                }
            }
            _ => errors.push(format!(
                "{}: tts:labelStrip is not a string",
                name(t.subject)
            )),
        }
    }
    errors.sort();
    errors.dedup();
    errors
}

/// A computed facet's pattern (`tts:select`) as the readers inline it after `?f a <class> .`,
/// where `?f` is bound (so `OPTIONAL` in it keeps the features without a value): `$this` (or
/// `?this`) as `f`, `?value` as `v` and every other variable `?x` as `?x_` followed by `v`'s
/// name, so that it meets no variable outside it. IRIs, strings and comments are left as
/// they are. An error if its braces do not balance, so that it cannot close the query's
/// group early.
pub fn inline_select(pattern: &str, f: &str, v: &str) -> Result<String, String> {
    let suffix = v.trim_start_matches(['?', '$']);
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut chars = pattern.chars().peekable();
    let mut last: Option<char> = None;
    let mut depth = 0usize;
    while let Some(c) = chars.next() {
        match c {
            // An IRI, to its end, unless it is a comparison (`?a < ?b`, `?s<200`): after a
            // term (a name, a number, a closing parenthesis) or holding a space, it is one.
            '<' if !last.is_some_and(|l| l.is_alphanumeric() || "_)\"'".contains(l)) => {
                let rest: String = chars
                    .clone()
                    .take_while(|&d| d != '>' && d != '\n')
                    .collect();
                let iri = !rest.starts_with('=')
                    && !rest.contains(|d: char| d.is_whitespace() || "<\"{}|^`\\".contains(d))
                    && chars.clone().nth(rest.chars().count()) == Some('>');
                out.push('<');
                if iri {
                    for _ in 0..=rest.chars().count() {
                        out.extend(chars.next());
                    }
                    last = Some('>');
                    continue;
                }
            }
            '"' | '\'' => {
                out.push(c);
                let mut escaped = false;
                for d in chars.by_ref() {
                    out.push(d);
                    if escaped {
                        escaped = false;
                    } else if d == '\\' {
                        escaped = true;
                    } else if d == c {
                        break;
                    }
                }
            }
            '#' => {
                for d in chars.by_ref() {
                    if d == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '{' => {
                depth += 1;
                out.push(c);
            }
            '}' => {
                depth = depth
                    .checked_sub(1)
                    .ok_or("closes a brace it did not open")?;
                out.push(c);
            }
            '?' | '$'
                if chars
                    .peek()
                    .is_some_and(|d| d.is_alphanumeric() || *d == '_') =>
            {
                let mut name = String::new();
                while let Some(&d) = chars.peek() {
                    if d.is_alphanumeric() || d == '_' {
                        name.push(d);
                        chars.next();
                    } else {
                        break;
                    }
                }
                match name.as_str() {
                    "this" => out.push_str(f),
                    "value" => out.push_str(v),
                    _ => {
                        out.push('?');
                        out.push_str(&name);
                        out.push('_');
                        out.push_str(suffix);
                    }
                }
                last = Some('a');
                continue;
            }
            _ => out.push(c),
        }
        last = Some(c);
    }
    if depth > 0 {
        return Err("opens a brace it does not close".to_owned());
    }
    Ok(format!(
        " {} .",
        out.trim().trim_end_matches('.').trim_end()
    ))
}

/// What is wrong with a computed facet's pattern (`tts:select`), if anything: inlined as the
/// readers do ([`inline_select`]), it must parse, bind `?value`, and call no service but
/// TripleTrail's own, which read the store (a map tile must not wait on another endpoint).
pub fn check_select(pattern: &str) -> Result<(), String> {
    let inlined = inline_select(pattern, "?f", "?v")?;
    let query = spargebra::SparqlParser::new()
        .parse_query(&format!(
            "SELECT * WHERE {{ ?f a <urn:tripletrail:class> .{inlined}\n}}"
        ))
        .map_err(|e| format!("does not parse: {e}"))?;
    let spargebra::Query::Select { pattern, .. } = query else {
        unreachable!("a SELECT query");
    };
    let mut scope = HashSet::new();
    pattern.on_in_scope_variable(|v| {
        scope.insert(v.as_str().to_owned());
    });
    if !scope.contains("v") {
        return Err("binds no ?value".to_owned());
    }
    let mut services = Vec::new();
    select_services(&pattern, &mut services);
    match services
        .into_iter()
        .find(|s| !BUILT_IN_SERVICES.contains(&s.trim_start_matches('<').trim_end_matches('>')))
    {
        Some(other) => Err(format!(
            "calls SERVICE {other}, not one of TripleTrail's own"
        )),
        None => Ok(()),
    }
}

/// The names of the services a pattern calls, in its sub-patterns and `EXISTS` too.
fn select_services(p: &GraphPattern, out: &mut Vec<String>) {
    use GraphPattern as G;
    match p {
        G::Bgp { .. } | G::Path { .. } | G::Values { .. } => {}
        G::Join { left, right }
        | G::Lateral { left, right }
        | G::Union { left, right }
        | G::Minus { left, right } => {
            select_services(left, out);
            select_services(right, out);
        }
        G::LeftJoin {
            left,
            right,
            expression,
        } => {
            select_services(left, out);
            select_services(right, out);
            if let Some(e) = expression {
                expression_services(e, out);
            }
        }
        G::Filter { expr, inner } => {
            expression_services(expr, out);
            select_services(inner, out);
        }
        G::Extend {
            inner, expression, ..
        } => {
            expression_services(expression, out);
            select_services(inner, out);
        }
        G::OrderBy { inner, expression } => {
            for e in expression {
                match e {
                    OrderExpression::Asc(e) | OrderExpression::Desc(e) => {
                        expression_services(e, out)
                    }
                }
            }
            select_services(inner, out);
        }
        G::Group {
            inner, aggregates, ..
        } => {
            for (_, a) in aggregates {
                if let AggregateExpression::FunctionCall { expr, .. } = a {
                    expression_services(expr, out);
                }
            }
            select_services(inner, out);
        }
        G::Graph { inner, .. }
        | G::Project { inner, .. }
        | G::Distinct { inner }
        | G::Reduced { inner }
        | G::Slice { inner, .. } => select_services(inner, out),
        G::Service { name, inner, .. } => {
            out.push(name.to_string());
            select_services(inner, out);
        }
    }
}

fn expression_services(e: &Expression, out: &mut Vec<String>) {
    use Expression as E;
    match e {
        E::Exists(p) => select_services(p, out),
        E::NamedNode(_) | E::Literal(_) | E::Variable(_) | E::Bound(_) => {}
        E::Or(a, b)
        | E::And(a, b)
        | E::Equal(a, b)
        | E::SameTerm(a, b)
        | E::Greater(a, b)
        | E::GreaterOrEqual(a, b)
        | E::Less(a, b)
        | E::LessOrEqual(a, b)
        | E::Add(a, b)
        | E::Subtract(a, b)
        | E::Multiply(a, b)
        | E::Divide(a, b) => {
            expression_services(a, out);
            expression_services(b, out);
        }
        E::UnaryPlus(a) | E::UnaryMinus(a) | E::Not(a) => expression_services(a, out),
        E::In(a, list) => {
            expression_services(a, out);
            list.iter().for_each(|e| expression_services(e, out));
        }
        E::If(a, b, c) => {
            expression_services(a, out);
            expression_services(b, out);
            expression_services(c, out);
        }
        E::Coalesce(list) | E::FunctionCall(_, list) => {
            list.iter().for_each(|e| expression_services(e, out))
        }
    }
}

/// A shape set from its files, checked: the errors otherwise, each naming its file or shape.
pub fn load(files: &[SetFile]) -> Result<Graph, Vec<String>> {
    let mut graph = Graph::new();
    let mut errors = Vec::new();
    for file in files {
        // Blank node labels are each file's own.
        let parser = RdfParser::from_format(RdfFormat::Turtle).rename_blank_nodes();
        for quad in parser.for_slice(file.text.as_bytes()) {
            match quad {
                Ok(q) => {
                    graph.insert(&q.into());
                }
                Err(e) => {
                    errors.push(format!("{}: {e}", file.name));
                    break;
                }
            }
        }
    }
    errors.extend(check(&graph));
    if errors.is_empty() {
        Ok(graph)
    } else {
        Err(errors)
    }
}

/// A file name from a key: letters, digits, `_` and `-`.
fn file_name(key: &str, taken: &mut HashSet<String>) -> String {
    let base: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base = if base.is_empty() {
        "shape".to_owned()
    } else {
        base
    };
    let mut name = format!("{base}.ttl");
    let mut n = 2;
    while !taken.insert(name.to_ascii_lowercase()) {
        name = format!("{base}_{n}.ttl");
        n += 1;
    }
    name
}

/// A shape set as files: one per named node shape (named by its `tts:key`), with its
/// property shapes, and `_set.ttl` with the rest (the class hierarchy, the set itself).
pub fn files_of(graph: &Graph) -> Vec<SetFile> {
    let property = sh("property");
    let key = tts("key");
    let mut taken = HashSet::new();
    taken.insert("_set.ttl".to_owned());
    let mut placed: HashSet<NamedOrBlankNode> = HashSet::new();
    let mut files = Vec::new();
    let mut nodes: Vec<NamedOrBlankNode> = node_shapes(graph)
        .into_iter()
        .filter(|n| matches!(n, NamedOrBlankNode::NamedNode(_)))
        .collect();
    nodes.sort_by_key(ToString::to_string);
    for node in nodes {
        let mut part = Graph::new();
        copy_all(graph, &mut part, node.as_ref(), &mut placed);
        for p in graph.objects_for_subject_predicate(&node, &property) {
            if let Some(p) = subject_of(p) {
                copy_all(graph, &mut part, p, &mut placed);
            }
        }
        let stem = match graph.object_for_subject_predicate(&node, &key) {
            Some(TermRef::Literal(l)) => l.value().to_owned(),
            _ => match &node {
                NamedOrBlankNode::NamedNode(n) => n
                    .as_str()
                    .rsplit(['#', '/', ':'])
                    .next()
                    .unwrap_or("shape")
                    .to_owned(),
                NamedOrBlankNode::BlankNode(_) => "shape".to_owned(),
            },
        };
        files.push(SetFile {
            name: file_name(&stem, &mut taken),
            text: to_turtle(&part),
        });
    }
    // Each map view in a file of its own, `view-{key}`.
    let mut views: Vec<NamedOrBlankNode> = graph
        .subjects_for_predicate_object(rdf::TYPE, &tts("MapView"))
        .filter(|v| matches!(v, NamedOrBlankNodeRef::NamedNode(_)))
        .map(NamedOrBlankNodeRef::into_owned)
        .collect();
    views.sort_by_key(ToString::to_string);
    for view in views {
        if placed.contains(&view) {
            continue;
        }
        let mut part = Graph::new();
        copy_all(graph, &mut part, view.as_ref(), &mut placed);
        let stem = match graph.object_for_subject_predicate(&view, &key) {
            Some(TermRef::Literal(l)) => l.value().to_owned(),
            _ => match &view {
                NamedOrBlankNode::NamedNode(n) => n
                    .as_str()
                    .rsplit(['#', '/', ':'])
                    .next()
                    .unwrap_or("view")
                    .to_owned(),
                NamedOrBlankNode::BlankNode(_) => "view".to_owned(),
            },
        };
        files.push(SetFile {
            name: file_name(&format!("view-{stem}"), &mut taken),
            text: to_turtle(&part),
        });
    }
    let mut rest = Graph::new();
    for t in graph.iter() {
        if matches!(t.subject, NamedOrBlankNodeRef::NamedNode(_))
            && !placed.contains(&t.subject.into_owned())
        {
            copy_all(graph, &mut rest, t.subject, &mut placed);
        }
    }
    if !rest.is_empty() {
        files.push(SetFile {
            name: "_set.ttl".to_owned(),
            text: to_turtle(&rest),
        });
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Graph {
        let mut graph = Graph::new();
        for quad in RdfParser::from_format(RdfFormat::Turtle).for_slice(text.as_bytes()) {
            graph.insert(&Triple::from(quad.unwrap()));
        }
        graph
    }

    /// #1916: a shape that refines those of two classes changes each of them and merges none; a
    /// change to it in a higher set reaches both, but not what a class's own shape says.
    #[test]
    fn a_refining_shape_of_several_classes_refines_each() {
        const PREFIXES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
            @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
            @prefix ex: <http://example.org/> .\n";
        let set = |text: &str| parse(&format!("{PREFIXES}{text}"));
        let generated = set(
            "<urn:tripletrail:shape:A> a sh:NodeShape ; sh:targetClass ex:A ; tts:key \"A\" ;\n\
               sh:property [ sh:path ex:a ; tts:key \"a\" ] .\n\
             <urn:tripletrail:shape:B> a sh:NodeShape ; sh:targetClass ex:B ; tts:key \"B\" ;\n\
               sh:property [ sh:path ex:b ; tts:key \"b\" ] .\n",
        );
        let data = set(
            "ex:S a sh:NodeShape ; sh:targetClass ex:A, ex:B ; tts:inProfile ex:P ;\n\
               sh:property [ sh:path ex:year ; sh:maxCount 1 ] .\n",
        );
        // What the map reads of each class: its key, profiles and paths.
        let read = |own: Option<&Graph>| -> Vec<String> {
            let mut all = overlay(&generated, &data);
            let mut uppers = vec![&data];
            if let Some(own) = own {
                all = overlay(&all, own);
                uppers.push(own);
            }
            let all = lend(&all, &generated, &uppers);
            let all = crate::shapes::project(&all, Some(Reader::OgcFeatures), &[]);
            let said = |s: NamedOrBlankNodeRef<'_>, p: &NamedNode| -> Vec<String> {
                let mut v: Vec<String> = all
                    .objects_for_subject_predicate(s, p)
                    .map(|o| match o {
                        TermRef::NamedNode(n) => n.as_str().replace("http://example.org/", ""),
                        TermRef::Literal(l) => l.value().to_owned(),
                        _ => "_".to_owned(),
                    })
                    .collect();
                v.sort();
                v
            };
            let mut out: Vec<String> = node_shapes(&all)
                .iter()
                .map(|n| {
                    let mut paths: Vec<String> = all
                        .objects_for_subject_predicate(n, &sh("property"))
                        .filter_map(subject_of)
                        .flat_map(|p| said(p, &sh("path")))
                        .collect();
                    paths.sort();
                    paths.dedup();
                    format!(
                        "{} {} {}",
                        said(n.as_ref(), &tts("key")).join(","),
                        said(n.as_ref(), &tts("inProfile")).join(","),
                        paths.join(",")
                    )
                })
                .collect();
            out.sort();
            out
        };
        assert_eq!(read(None), ["A P a,year", "B P b,year"]);
        let own = set("ex:S tts:refines true ; tts:inProfile ex:Q .\n\
             ex:S a sh:NodeShape ; sh:targetClass ex:A, ex:B .\n");
        assert_eq!(read(Some(&own)), ["A Q a,year", "B Q b,year"]);
        let own = set(
            "<urn:tripletrail:shape:A> a sh:NodeShape ; sh:targetClass ex:A ;\n\
               tts:refines true ; tts:inProfile ex:R .\n",
        );
        assert_eq!(read(Some(&own)), ["A R a,year", "B P b,year"]);
    }

    const GENERATED: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.org/> .\n\
        <urn:tripletrail:shape:Signal> a sh:NodeShape ; sh:targetClass ex:Signal .\n\
        <urn:tripletrail:shape:Track> a sh:NodeShape ; sh:targetClass ex:Track .\n\
        <urn:tripletrail:shape:Switch> a sh:NodeShape ; sh:targetClass ex:Switch .\n";

    fn hidden(all: &Graph, class: &str) -> bool {
        let node = NamedNode::new_unchecked(format!("urn:tripletrail:shape:{class}"));
        all.object_for_subject_predicate(&node, &tts("hiddenFrom"))
            .is_some()
    }

    /// A plain constraint shape gets no quality facet of its own (#1482): it joins its class's
    /// other node shape, which has one, and a facet would make it a class of its own.
    #[test]
    fn a_plain_shape_gets_no_quality_facet() {
        // A generated shape says what the readers read (here its key).
        let generated = parse(&format!(
            "{GENERATED}<urn:tripletrail:shape:Signal> <{TTS}key> \"Signal\" .\n"
        ));
        let upper = parse(
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             @prefix ex: <http://example.org/> .\n\
             ex:set tts:qualityReport <urn:report> .\n\
             ex:SignalShape a sh:NodeShape ; sh:targetClass ex:Signal .\n",
        );
        let out = add_quality(&overlay(&generated, &upper), &[&upper]);
        let signal = NamedNode::new_unchecked("http://example.org/SignalShape");
        assert!(
            out.object_for_subject_predicate(&signal, &sh("property"))
                .is_none()
        );
        let generated_signal = NamedNode::new_unchecked("urn:tripletrail:shape:Signal");
        assert!(
            out.object_for_subject_predicate(&generated_signal, &sh("property"))
                .is_some(),
            "{}",
            out
        );
    }

    /// DR 0019 point 6: a class is declared by any node shape above that targets it, or that
    /// is the class, whatever its IRI or annotations; the generated shape of a class nobody
    /// declares is hidden from every reader the setting names (#1481).
    #[test]
    fn a_plain_shape_declares_its_class() {
        let generated = parse(GENERATED);
        let own = parse(
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             @prefix ex: <http://example.org/> .\n\
             ex:SignalShape a sh:NodeShape ; sh:targetClass ex:Signal .\n\
             ex:Track a rdfs:Class , sh:NodeShape .\n",
        );
        let all = overlay(&generated, &own);
        let readers: Vec<NamedNode> = Reader::ALL.iter().map(|r| r.iri()).collect();
        let out = hide_generated(&all, &generated, &[&own], &readers);
        assert!(!hidden(&out, "Signal"), "targeted by a plain shape");
        assert!(!hidden(&out, "Track"), "a class that is its own node shape");
        assert!(hidden(&out, "Switch"), "no shape declares it");
        let switch = NamedNode::new_unchecked("urn:tripletrail:shape:Switch");
        assert_eq!(
            out.objects_for_subject_predicate(&switch, &tts("hiddenFrom"))
                .count(),
            Reader::ALL.len()
        );
        // Without the setting and without tts:hidesGenerated, nothing is hidden.
        let out = hide_generated(&all, &generated, &[&own], &[]);
        assert!(!hidden(&out, "Switch"));
    }
}
