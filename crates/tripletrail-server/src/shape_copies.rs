//! A dataset's own shape as the shape of a row rule (enterprise#330): a copy in the policy
//! file, with a note of its source, never the shape itself. Whoever edits a shape to validate the
//! data does not decide who sees it, so a change of the source changes no rule: the Access
//! page shows the difference, and an admin takes the new version over as any policy change.
//!
//! The copy is one node shape with everything it refers to written in place, and only what
//! decides whether a resource conforms: no names, messages or display settings, and the
//! targets of the shapes it refers to, which SHACL ignores there, left out.

use crate::policy_edit;
use std::collections::{HashMap, HashSet};
use tripletrail::oxigraph::model::vocab::{rdf, rdfs};
use tripletrail::oxigraph::model::{
    BlankNode, Graph, NamedNode, NamedNodeRef, NamedOrBlankNode, NamedOrBlankNodeRef, Term,
    TermRef, Triple,
};
use tripletrail::{RowRule, check_row_shapes};

const SH: &str = "http://www.w3.org/ns/shacl#";
const OWL_CLASS: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2002/07/owl#Class");
/// The note of the source, on the copy.
const SOURCE: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/ns/prov#wasDerivedFrom");

/// The `sh:` terms that describe a shape and decide nothing. Not `sh:defaultValue`: validation
/// takes it for the value of a property that has none.
const DESCRIBING: [&str; 6] = [
    "name",
    "description",
    "message",
    "severity",
    "order",
    "group",
];
const TARGETS: [&str; 4] = [
    "targetClass",
    "targetNode",
    "targetSubjectsOf",
    "targetObjectsOf",
];
/// The terms whose value is a shape, and those whose value is a list of shapes.
const SHAPES: [&str; 4] = ["property", "node", "not", "qualifiedValueShape"];
const SHAPE_LISTS: [&str; 3] = ["and", "or", "xone"];
/// The most triples of a copy: a shape that others share is written once for each use.
const MOST: usize = 2_000;

fn sh(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{SH}{local}"))
}

/// The dataset's shape `source` as the policy shape `id`, or why it cannot be one.
pub(crate) fn copy(
    graph: &Graph,
    source: &NamedNode,
    id: &NamedNode,
) -> Result<Vec<Triple>, String> {
    let mut copier = Copier {
        graph,
        // The parameters of constraint components that someone wrote (SHACL-SPARQL): such a
        // constraint is a predicate outside `sh:`, and must not get lost.
        parameters: graph
            .triples_for_predicate(&sh("parameter"))
            .filter_map(|t| node(t.object))
            .filter_map(
                |p| match graph.object_for_subject_predicate(p, &sh("path")) {
                    Some(TermRef::NamedNode(p)) => Some(p.into_owned()),
                    _ => None,
                },
            )
            .collect(),
        within: Vec::new(),
        out: Vec::new(),
    };
    // Targets that the data gives, which `written` adds to the shapes.
    if graph
        .subjects_for_predicate_object(&sh("shape"), source)
        .next()
        .is_some()
    {
        return Err(
            "Resources of the data name it with sh:shape, which a rule does not follow".to_owned(),
        );
    }
    copier.shape(source.as_ref().into(), id.clone().into(), true)?;
    let mut out = copier.out;
    if !out
        .iter()
        .any(|t| t.subject == id.clone().into() && !is_target(&t.predicate))
    {
        return Err("It has no conditions".to_owned());
    }
    // A shape that is a class targets its instances. The copy, with its own name, says so.
    if [rdfs::CLASS, OWL_CLASS, sh("ShapeClass").as_ref()]
        .iter()
        .any(|c| graph.contains(&Triple::new(source.clone(), rdf::TYPE, *c)))
    {
        out.push(Triple::new(id.clone(), sh("targetClass"), source.clone()));
    }
    out.push(Triple::new(id.clone(), rdf::TYPE, sh("NodeShape")));
    out.push(Triple::new(id.clone(), SOURCE, source.clone()));
    Ok(out)
}

fn is_target(p: &NamedNode) -> bool {
    p.as_str()
        .strip_prefix(SH)
        .is_some_and(|l| TARGETS.contains(&l))
}

fn node(t: TermRef<'_>) -> Option<NamedOrBlankNodeRef<'_>> {
    match t {
        TermRef::NamedNode(n) => Some(n.into()),
        TermRef::BlankNode(b) => Some(b.into()),
        _ => None,
    }
}

struct Copier<'a> {
    graph: &'a Graph,
    parameters: HashSet<NamedNode>,
    /// The nodes being copied, from the shape down: one that comes back is a cycle.
    within: Vec<NamedOrBlankNode>,
    out: Vec<Triple>,
}

impl Copier<'_> {
    fn enter(&mut self, from: NamedOrBlankNodeRef<'_>) -> Result<(), String> {
        let from = from.into_owned();
        if self.within.contains(&from) {
            return Err(format!("It refers to itself, through {from}"));
        }
        if self.out.len() > MOST {
            return Err(format!(
                "With what it refers to, it has over {MOST} triples"
            ));
        }
        self.within.push(from);
        Ok(())
    }

    fn put(&mut self, s: &NamedOrBlankNode, p: NamedNodeRef<'_>, o: impl Into<Term>) {
        self.out.push(Triple::new(s.clone(), p, o));
    }

    /// The shape `from`, written about `to`.
    fn shape(
        &mut self,
        from: NamedOrBlankNodeRef<'_>,
        to: NamedOrBlankNode,
        top: bool,
    ) -> Result<(), String> {
        let graph = self.graph;
        self.enter(from)?;
        let mut any = false;
        for t in graph.triples_for_subject(from) {
            any = true;
            let Some(local) = t.predicate.as_str().strip_prefix(SH) else {
                // Also the one that TripleTrail adds to SHACL's.
                if t.predicate == tripletrail::shacl::vocab::tts::ORDERED_PERIOD
                    || self.parameters.contains(&t.predicate.into_owned())
                {
                    return Err(format!(
                        "It has a constraint that rules do not have, {}",
                        t.predicate
                    ));
                }
                continue;
            };
            if DESCRIBING.contains(&local) || (!top && TARGETS.contains(&local)) {
                continue;
            }
            if local == "deactivated"
                && matches!(t.object, TermRef::Literal(l) if matches!(l.value(), "true" | "1"))
            {
                // Such a shape holds for everything, so as a rule it would hide nothing.
                if top {
                    return Err("It is deactivated".to_owned());
                }
            }
            let object = if SHAPES.contains(&local) {
                self.nested(t.object)?
            } else if SHAPE_LISTS.contains(&local) {
                self.value(t.object, true)?
            } else {
                self.value(t.object, false)?
            };
            self.put(&to, t.predicate, object);
        }
        if !any {
            return Err(format!(
                "It refers to {from}, which the dataset's shapes do not have"
            ));
        }
        self.within.pop();
        Ok(())
    }

    /// A shape that another refers to, in a blank node of its own.
    fn nested(&mut self, from: TermRef<'_>) -> Result<Term, String> {
        let from = node(from).ok_or_else(|| format!("It refers to {from}, which is no shape"))?;
        let to = BlankNode::default();
        self.shape(from, to.clone().into(), false)?;
        Ok(to.into())
    }

    /// A value: a blank node with all it has, such as a path or a list, whose members are
    /// shapes when `shapes` says so; anything else as it is.
    fn value(&mut self, from: TermRef<'_>, shapes: bool) -> Result<Term, String> {
        let TermRef::BlankNode(b) = from else {
            return Ok(from.into_owned());
        };
        let graph = self.graph;
        // A list is walked, not nested: it may be long.
        if graph.object_for_subject_predicate(b, rdf::FIRST).is_some() {
            let head = BlankNode::default();
            let mut at = NamedOrBlankNode::from(head.clone());
            let mut cell = b;
            for _ in 0..=MOST {
                let (Some(first), Some(rest)) = (
                    graph.object_for_subject_predicate(cell, rdf::FIRST),
                    graph.object_for_subject_predicate(cell, rdf::REST),
                ) else {
                    return Err("One of its lists has no end".to_owned());
                };
                let member = if shapes {
                    self.nested(first)?
                } else {
                    self.value(first, false)?
                };
                self.put(&at, rdf::FIRST, member);
                match rest {
                    TermRef::BlankNode(next) => {
                        let node = BlankNode::default();
                        self.put(&at, rdf::REST, node.clone());
                        at = node.into();
                        cell = next;
                    }
                    rest => {
                        self.put(&at, rdf::REST, rest.into_owned());
                        return Ok(head.into());
                    }
                }
            }
            return Err(format!("One of its lists has over {MOST} members"));
        }
        self.enter(b.into())?;
        let to = BlankNode::default();
        let subject = NamedOrBlankNode::from(to.clone());
        for t in graph.triples_for_subject(b) {
            let object = self.value(t.object, false)?;
            self.put(&subject, t.predicate, object);
        }
        self.within.pop();
        Ok(to.into())
    }
}

/// The source that the policy shape `id` notes, when it is a copy.
pub(crate) fn source(id: &NamedNode, triples: &[Triple]) -> Option<NamedNode> {
    let mut found = triples
        .iter()
        .filter(|t| t.predicate == SOURCE && t.subject == id.clone().into());
    match (found.next().map(|t| &t.object), found.next()) {
        (Some(Term::NamedNode(n)), None) => Some(n.clone()),
        _ => None,
    }
}

/// `triples`, the shape `id`, as Turtle that is the same for the same shape, whatever the order
/// of its triples and the names of its blank nodes.
pub(crate) fn turtle(id: &NamedNode, triples: &[Triple]) -> Result<String, String> {
    policy_edit::shape_turtle(id.as_str(), sorted(triples.to_vec()))
}

fn sorted(mut triples: Vec<Triple>) -> Vec<Triple> {
    type Under<'a> = HashMap<&'a BlankNode, Vec<&'a Triple>>;
    fn text(t: &Term, under: &Under<'_>, depth: usize) -> String {
        match t {
            Term::BlankNode(b) if depth < 200 => {
                let mut inside: Vec<String> = under
                    .get(b)
                    .into_iter()
                    .flatten()
                    .map(|t| {
                        let object = text(&t.object, under, depth + 1);
                        format!("{} {object}", rank(&t.predicate))
                    })
                    .collect();
                inside.sort();
                format!("[{}]", inside.join(";"))
            }
            other => other.to_string(),
        }
    }
    /// The class and the path first, as people write them.
    fn rank(p: &NamedNode) -> String {
        let first = match p.as_str().strip_prefix(SH) {
            _ if *p == rdf::TYPE => 0,
            _ if *p == SOURCE => 1,
            Some(l) if l.starts_with("target") => 2,
            Some("path") => 3,
            _ => 4,
        };
        format!("{first}{}", p.as_str())
    }
    let keys: Vec<(String, String)> = {
        let mut under: Under<'_> = HashMap::new();
        for t in &triples {
            if let NamedOrBlankNode::BlankNode(b) = &t.subject {
                under.entry(b).or_default().push(t);
            }
        }
        triples
            .iter()
            .map(|t| (rank(&t.predicate), text(&t.object, &under, 0)))
            .collect()
    };
    let mut keyed: Vec<_> = keys.into_iter().zip(triples.drain(..)).collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    keyed.into_iter().map(|(_, t)| t).collect()
}

/// Why each rule ("visibleIf", …) cannot have the shape `id` of `triples`.
pub(crate) fn refused(
    id: &NamedNode,
    triples: &[Triple],
) -> serde_json::Map<String, serde_json::Value> {
    let graph: Graph = triples.iter().collect();
    let shape = Term::from(id.clone());
    let rules = [
        (
            "visibleIf",
            RowRule::VisibleIf {
                shape: shape.clone(),
                references: true,
            },
        ),
        (
            "editableIf",
            RowRule::EditableIf {
                shape: shape.clone(),
            },
        ),
        ("hideProperties", RowRule::HideProperties { shape }),
    ];
    rules
        .into_iter()
        .filter_map(|(name, rule)| {
            let why = check_row_shapes(&graph, &[rule]).err()?;
            Some((name.to_owned(), why.into()))
        })
        .collect()
}

/// The properties that `id` tests and that a resource without a value for them passes: no
/// `sh:minCount` or `sh:hasValue` asks for one. A shape written to validate data is often so.
pub(crate) fn passes_without(id: &NamedNode, triples: &[Triple]) -> Vec<String> {
    let has = |s: &NamedOrBlankNode, local: &str| {
        triples
            .iter()
            .find(|t| t.subject == *s && t.predicate == sh(local))
            .map(|t| &t.object)
    };
    let properties: Vec<(NamedOrBlankNode, &Term)> = triples
        .iter()
        .filter(|t| t.subject == id.clone().into() && t.predicate == sh("property"))
        .filter_map(|t| match &t.object {
            Term::BlankNode(b) => Some(NamedOrBlankNode::from(b.clone())),
            _ => None,
        })
        .filter_map(|s| Some((s.clone(), has(&s, "path")?)))
        .collect();
    let asks = |s: &NamedOrBlankNode| {
        has(s, "hasValue").is_some()
            || matches!(has(s, "minCount"), Some(Term::Literal(l)) if !l.value().trim_start_matches(['+', '0']).is_empty())
    };
    let mut out: Vec<String> = Vec::new();
    for (s, path) in &properties {
        let Term::NamedNode(name) = path else {
            continue;
        };
        let conditions = triples.iter().filter(|t| t.subject == *s).count() > 1;
        // `sh:maxCount 0` is about having none.
        let none = matches!(has(s, "maxCount"), Some(Term::Literal(l)) if l.value() == "0");
        if conditions
            && !none
            && !properties.iter().any(|(o, p)| p == path && asks(o))
            && !out.iter().any(|x| x == name.as_str())
        {
            out.push(name.as_str().to_owned());
        }
    }
    out.sort();
    out
}

/// The name that `graph` gives its shape: `rdfs:label` or `sh:name`, in English if it can.
pub(crate) fn label(graph: &Graph, shape: &NamedNode) -> Option<String> {
    let name = sh("name");
    [rdfs::LABEL, name.as_ref()]
        .into_iter()
        .flat_map(|p| graph.objects_for_subject_predicate(shape, p))
        .filter_map(|o| match o {
            TermRef::Literal(l) => Some((
                !matches!(l.language(), None | Some("en")),
                l.value().to_owned(),
            )),
            _ => None,
        })
        .min()
        .map(|(_, l)| l)
}

/// The classes that the shape `id` of `triples` is about.
pub(crate) fn classes(id: &NamedNode, triples: &[Triple]) -> Vec<String> {
    let mut out: Vec<String> = triples
        .iter()
        .filter(|t| t.subject == id.clone().into() && t.predicate == sh("targetClass"))
        .filter_map(|t| match &t.object {
            Term::NamedNode(n) => Some(n.as_str().to_owned()),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

/// The classes that `shape` of `graph` targets, for a shape that has no copy.
pub(crate) fn targets(graph: &Graph, shape: &NamedNode) -> Vec<String> {
    let mut out: Vec<String> = graph
        .objects_for_subject_predicate(shape, &sh("targetClass"))
        .filter_map(|o| match o {
            TermRef::NamedNode(n) => Some(n.as_str().to_owned()),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tripletrail::oxigraph::io::{RdfFormat, RdfParser};

    fn graph(turtle: &str) -> Graph {
        let head = "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://e/> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
            @prefix tts: <http://w3id.org/tripletrail/shapes#> .
            @prefix sg: <https://matdata.eu/ns/sparql-guard#> . ";
        let mut out = Graph::new();
        for t in RdfParser::from_format(RdfFormat::Turtle)
            .for_slice(format!("{head}{turtle}").as_bytes())
        {
            out.insert(&Triple::from(t.unwrap()));
        }
        out
    }

    fn id() -> NamedNode {
        NamedNode::new_unchecked("urn:copy")
    }

    fn copied(shapes: &str) -> Result<String, String> {
        let source = NamedNode::new_unchecked("http://e/S");
        turtle(&id(), &copy(&graph(shapes), &source, &id())?)
    }

    #[test]
    fn a_copy_holds_what_its_shape_refers_to_and_notes_its_source() {
        let got = copied(
            "ex:S a sh:NodeShape ; rdfs:label \"Sections\" ; sh:targetClass ex:Section ;
               sh:property ex:lineRule ; sh:or ( ex:Open [ sh:not ex:Secret ] ) .
             ex:lineRule a sh:PropertyShape ; sh:path ( ex:part ex:line ) ; sh:in ( \"25\" 36 ) ;
               sh:message \"Which line?\" ; sh:order 1 .
             ex:Open sh:targetClass ex:Other ; sh:property [ sh:path ex:status ; sh:hasValue \"open\" ] .
             ex:Secret sh:class ex:SecretThing .",
        )
        .unwrap();
        assert_eq!(
            got,
            "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix sg: <https://matdata.eu/ns/sparql-guard#> .

<urn:copy> a sh:NodeShape ;
    <http://www.w3.org/ns/prov#wasDerivedFrom> <http://e/S> ;
    sh:targetClass <http://e/Section> ;
    sh:or ( [
            sh:property [
                sh:path <http://e/status> ;
                sh:hasValue \"open\"
            ]
        ] [
            sh:not [
                sh:class <http://e/SecretThing>
            ]
        ] ) ;
    sh:property [
        sh:path ( <http://e/part> <http://e/line> ) ;
        sh:in ( \"25\" \"36\"^^<http://www.w3.org/2001/XMLSchema#integer> )
    ] .
"
        );
        // A policy file takes it, and gives the same shape back.
        let file =
            policy_edit::write_shape("@prefix e: <http://e/> .\n", "urn:copy", &got).unwrap();
        let shapes = policy_edit::shapes(&file).unwrap();
        assert_eq!(shapes.len(), 1, "{file}");
        assert_eq!(
            source(&id(), &shapes[0].triples).unwrap().as_str(),
            "http://e/S"
        );
        assert_eq!(turtle(&id(), &shapes[0].triples).unwrap(), got);
    }

    #[test]
    fn a_shape_that_is_a_class_is_about_its_instances() {
        for types in ["rdfs:Class, sh:NodeShape", "sh:ShapeClass"] {
            let got = copied(&format!(
                "ex:S a {types} ; sh:property [ sh:path ex:p ; sh:minCount 1 ] ."
            ))
            .unwrap();
            assert!(got.contains("sh:targetClass <http://e/S>"), "{got}");
        }
    }

    #[test]
    fn what_a_copy_would_lose_is_a_reason_not_to_make_one() {
        let shape = "ex:S a sh:NodeShape ; sh:targetClass ex:C ";
        for (rest, why) in [
            (". ", "no conditions"),
            (
                "; sh:deactivated true ; sh:property [ sh:path ex:p ; sh:minCount 1 ] .",
                "deactivated",
            ),
            ("; sh:node ex:Gone .", "http://e/Gone"),
            (
                "; sh:node ex:A . ex:A sh:property [ sh:path ex:p ; sh:node ex:A ] .",
                "refers to itself",
            ),
            (
                "; ex:max 5 . ex:Component sh:parameter [ sh:path ex:max ] .",
                "http://e/max",
            ),
            (
                "; sh:property [ sh:path ex:p ; tts:orderedPeriod true ] .",
                "orderedPeriod",
            ),
            (
                "; sh:node ex:A . ex:A sh:property [ sh:path ex:p ; tts:orderedPeriod true ] .",
                "orderedPeriod",
            ),
            ("; sh:nodeKind sh:IRI . ex:x sh:shape ex:S .", "sh:shape"),
        ] {
            let got = copied(&format!("{shape}{rest}")).unwrap_err();
            assert!(got.contains(why), "{rest}: {got}");
        }
        // A term that row rules do not have stays in, for the check to refuse.
        for term in [
            "sh:sparql [ sh:select \"SELECT $this {}\" ]",
            "sh:property [ sh:path ex:p ; sh:in ( 1 ) ; sh:defaultValue 2 ]",
        ] {
            let got = copied(&format!("{shape}; {term} .")).unwrap();
            let kept = ["sh:sparql", "sh:defaultValue"]
                .iter()
                .any(|t| got.contains(t));
            assert!(kept, "{got}");
        }
    }

    #[test]
    fn properties_that_may_be_missing_are_named() {
        let shape = |rest: &str| {
            let g = graph(&format!("ex:S sh:property {rest} ."));
            let c = copy(&g, &NamedNode::new_unchecked("http://e/S"), &id()).unwrap();
            passes_without(&id(), &c)
        };
        assert_eq!(shape("[ sh:path ex:p ; sh:in ( 1 ) ]"), ["http://e/p"]);
        assert_eq!(
            shape("[ sh:path ex:p ; sh:in ( 1 ) ; sh:minCount 0 ]"),
            ["http://e/p"]
        );
        for fine in [
            "[ sh:path ex:p ; sh:in ( 1 ) ; sh:minCount 1 ]",
            "[ sh:path ex:p ; sh:in ( 1 ) ], [ sh:path ex:p ; sh:minCount 1 ]",
            "[ sh:path ex:p ; sh:hasValue 1 ]",
            "[ sh:path ex:p ; sh:maxCount 0 ]",
            "[ sh:path ex:p ]",
        ] {
            assert!(shape(fine).is_empty(), "{fine}");
        }
    }
}
