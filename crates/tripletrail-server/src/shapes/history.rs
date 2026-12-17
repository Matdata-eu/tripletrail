//! The shapes history (#1347, step 1 of #1105): each write of a dataset's shapes records one
//! PROV-O activity. It says who wrote, when, why (the note), which version it made from which,
//! and what changed, shape by shape and field by field. The activity is written as
//! `history/<seq>.ttl` in the shapes folder, after the write is in place, and is never pruned.
//! The files together are the graph `urn:tripletrail:shapes:history`.
//!
//! A shape with an IRI is known by its IRI. A blank property shape is known by its node shape
//! and its `sh:path`, in SPARQL's syntax. A field is a predicate of the shape:
//! - one value on each side is `changed`, from the old value to the new;
//! - more values are `added` and `removed` one by one;
//! - a blank value (a list, a complex path, a nested shape) is compared and kept as its Turtle.
//!
//! `sh:property` is not a field: the property shapes are `added` and `removed` themselves, and
//! a removed shape keeps its Turtle.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use tripletrail::oxigraph::io::{RdfFormat, RdfParser, RdfSerializer};
use tripletrail::oxigraph::model::vocab::{rdf, rdfs, xsd};
use tripletrail::oxigraph::model::{
    BlankNode, Graph, Literal, NamedNode, NamedOrBlankNode, NamedOrBlankNodeRef, Term, TermRef,
    Triple,
};
use tripletrail::shapes;

/// The graph the history is read as.
pub(crate) const GRAPH: &str = "urn:tripletrail:shapes:history";
const FOLDER: &str = "history";
const PROV: &str = "http://www.w3.org/ns/prov#";
const SH: &str = "http://www.w3.org/ns/shacl#";
/// Field changes kept of one activity (a pack upgrade may touch many shapes).
const CAP: usize = 10_000;

/// Who wrote, what kind of write it was, and why.
#[derive(Clone, Copy, Default)]
pub(crate) struct Change<'a> {
    /// `files`, `file`, `customise`, `edit`, `rollback`, `git` or `pack`.
    pub(crate) kind: &'a str,
    /// The caller's agent IRI.
    pub(crate) by: Option<&'a str>,
    pub(crate) note: Option<&'a str>,
    /// The version a rollback restored.
    pub(crate) restored: Option<u64>,
}

impl<'a> Change<'a> {
    pub(crate) fn new(kind: &'a str, by: Option<&'a str>) -> Self {
        Self {
            kind,
            by,
            note: None,
            restored: None,
        }
    }

    pub(crate) fn with_note(self, note: Option<&'a str>) -> Self {
        Self {
            note: note.map(str::trim).filter(|n| !n.is_empty()),
            ..self
        }
    }
}

/// What the write made: a version of the own set, or a pack installed or removed.
pub(crate) enum Made {
    /// The version made, and the one it was made from.
    Version { made: u64, from: Option<u64> },
    /// The pack installed (`name@version`), and the one it replaced.
    Pack {
        made: String,
        replaced: Option<String>,
    },
    /// The pack removed.
    PackRemoved(String),
}

fn version(v: u64) -> NamedNode {
    NamedNode::new_unchecked(format!("urn:tripletrail:shapes:version:{v}"))
}

fn pack(label: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("urn:tripletrail:shapes:pack:{label}"))
}

fn prov(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{PROV}{local}"))
}

fn tts(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{}{local}", shapes::TTS))
}

fn sh(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{SH}{local}"))
}

/// Records the write that changed the layer from `before` to `after` in `folder`'s history.
/// Called under the shapes' write lock, after the write is in place: a failure here leaves
/// the write as it is, and the next write's changes still hold this one's. The next number is
/// taken from the folder under that lock, which is one process's: two servers writing one
/// shapes folder are not covered (as for the versions, which have the same limit).
pub(crate) fn record(folder: &Path, change: Change<'_>, before: &Graph, after: &Graph, made: Made) {
    if let Err(e) = write(folder, change, before, after, made) {
        eprintln!(
            "the shapes history of {} was not written: {e}",
            folder.display()
        );
    }
}

fn write(
    folder: &Path,
    change: Change<'_>,
    before: &Graph,
    after: &Graph,
    made: Made,
) -> std::io::Result<()> {
    let dir = folder.join(FOLDER);
    fs::create_dir_all(&dir)?;
    let seq = sequence(&dir).last().map_or(1, |s| s + 1);
    let activity = NamedNode::new_unchecked(format!("urn:tripletrail:shapes:change:{seq}"));
    let mut g = Graph::new();
    g.insert(&Triple::new(activity.clone(), rdf::TYPE, prov("Activity")));
    g.insert(&Triple::new(
        activity.clone(),
        prov("endedAtTime"),
        Literal::new_typed_literal(
            crate::admin::rfc3339(std::time::SystemTime::now()),
            xsd::DATE_TIME,
        ),
    ));
    if let Some(by) = change.by.and_then(|b| NamedNode::new(b).ok()) {
        g.insert(&Triple::new(
            activity.clone(),
            prov("wasAssociatedWith"),
            by,
        ));
    }
    g.insert(&Triple::new(
        activity.clone(),
        tts("changeKind"),
        Literal::new_simple_literal(change.kind),
    ));
    g.insert(&Triple::new(
        activity.clone(),
        tts("sequence"),
        Literal::new_typed_literal(seq.to_string(), xsd::INTEGER),
    ));
    if let Some(note) = change.note {
        g.insert(&Triple::new(
            activity.clone(),
            rdfs::COMMENT,
            Literal::new_simple_literal(note),
        ));
    }
    let revision = |g: &mut Graph, new: &NamedNode, old: Option<&NamedNode>| {
        g.insert(&Triple::new(
            activity.clone(),
            prov("generated"),
            new.clone(),
        ));
        g.insert(&Triple::new(new.clone(), rdf::TYPE, prov("Entity")));
        if let Some(old) = old {
            g.insert(&Triple::new(activity.clone(), prov("used"), old.clone()));
            g.insert(&Triple::new(
                new.clone(),
                prov("wasRevisionOf"),
                old.clone(),
            ));
        }
    };
    match made {
        Made::Version { made, from } => {
            revision(&mut g, &version(made), from.map(version).as_ref());
            if let Some(r) = change.restored {
                g.insert(&Triple::new(activity.clone(), tts("restored"), version(r)));
            }
        }
        Made::Pack { made, replaced } => {
            revision(&mut g, &pack(&made), replaced.as_deref().map(pack).as_ref());
        }
        Made::PackRemoved(label) => {
            g.insert(&Triple::new(
                activity.clone(),
                prov("invalidated"),
                pack(&label),
            ));
        }
    }
    let (changes, truncated) = diff(before, after);
    if truncated {
        g.insert(&Triple::new(
            activity.clone(),
            tts("truncated"),
            Literal::from(true),
        ));
    }
    for c in changes {
        let node = BlankNode::default();
        let mut add = |p: NamedNode, o: Term| g.insert(&Triple::new(node.clone(), p, o));
        add(rdf::TYPE.into_owned(), tts("ShapeChange").into());
        add(prov("wasGeneratedBy"), activity.clone().into());
        if let NamedOrBlankNode::NamedNode(shape) = &c.key.shape {
            add(tts("shape"), shape.clone().into());
        }
        if let Some((of, path)) = &c.key.of {
            add(tts("of"), of.clone().into());
            add(tts("path"), Literal::new_simple_literal(path).into());
        }
        add(tts("change"), Literal::new_simple_literal(c.change).into());
        if let Some(field) = c.field {
            add(tts("field"), field.into());
        }
        if let Some(old) = c.old {
            add(tts("oldValue"), old);
        }
        if let Some(new) = c.new {
            add(tts("newValue"), new);
        }
    }
    let mut text = Vec::new();
    let mut writer = RdfSerializer::from_format(RdfFormat::Turtle)
        .with_prefix("prov", PROV)
        .and_then(|w| w.with_prefix("tts", shapes::TTS))
        .and_then(|w| w.with_prefix("sh", SH))
        .map_err(std::io::Error::other)?
        .for_writer(&mut text);
    for t in &g {
        writer.serialize_triple(t)?;
    }
    writer.finish()?;
    let tmp = dir.join(format!(".{seq}.writing"));
    fs::write(&tmp, &text)?;
    fs::OpenOptions::new().write(true).open(&tmp)?.sync_all()?;
    fs::rename(&tmp, dir.join(format!("{seq}.ttl")))?;
    if let Ok(d) = fs::File::open(&dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// The numbers of the history's files, in order.
fn sequence(dir: &Path) -> Vec<u64> {
    let mut seqs: Vec<u64> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".ttl")?.parse().ok())
        .collect();
    seqs.sort_unstable();
    seqs
}

/// The history read so far, by shapes folder: the last record read, and the records as one
/// graph. A query reads only the records written since (#1347 review).
struct Read {
    last: u64,
    graph: Graph,
}

static READ: std::sync::Mutex<Option<std::collections::HashMap<std::path::PathBuf, Read>>> =
    std::sync::Mutex::new(None);

/// Whether a query on the shapes can read the history: it names its graph, or reads graphs
/// by a variable or with `FROM NAMED`. Others leave the history out (and do not read it).
pub(crate) fn reaches(query: &str) -> bool {
    if query.contains(GRAPH)
        || (query.contains("urn:tripletrail:shapes:") && query.contains("history"))
    {
        return true;
    }
    let upper = query.to_ascii_uppercase();
    if upper.contains("FROM NAMED") {
        return true;
    }
    // `GRAPH ?g` or `GRAPH $g`.
    upper
        .match_indices("GRAPH")
        .any(|(at, _)| upper[at + 5..].trim_start().starts_with(['?', '$']))
}

/// Calls `f` with the history of `folder`'s shapes as one graph (empty without one), reading
/// only the records written since the last call. A record that cannot be read is left out.
pub(crate) fn with_graph<R>(folder: &Path, f: impl FnOnce(&Graph) -> R) -> R {
    let mut read = READ
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let read = read.get_or_insert_with(Default::default);
    let entry = read.entry(folder.to_path_buf()).or_insert_with(|| Read {
        last: 0,
        graph: Graph::new(),
    });
    refresh(folder, entry);
    f(&entry.graph)
}

/// Reads the records after `read.last` into `read.graph`, or all of them again when the folder
/// holds fewer than were read (it was replaced). Answers how many files it read.
fn refresh(folder: &Path, read: &mut Read) -> usize {
    let dir = folder.join(FOLDER);
    let seqs = sequence(&dir);
    if seqs.last().copied().unwrap_or(0) < read.last {
        read.last = 0;
        read.graph = Graph::new();
    }
    let mut files = 0;
    let after = read.last;
    for seq in seqs.into_iter().filter(|s| *s > after) {
        read.last = seq;
        let Ok(text) = fs::read(dir.join(format!("{seq}.ttl"))) else {
            continue;
        };
        files += 1;
        let parsed: Result<Vec<Triple>, _> = RdfParser::from_format(RdfFormat::Turtle)
            .for_slice(&text)
            .map(|q| q.map(Triple::from))
            .collect();
        match parsed {
            Ok(triples) => {
                // Each file's blank nodes are its own.
                let mut renamed = std::collections::HashMap::new();
                for t in triples {
                    let subject = match t.subject {
                        NamedOrBlankNode::BlankNode(b) => NamedOrBlankNode::BlankNode(
                            renamed.entry(b).or_insert_with(BlankNode::default).clone(),
                        ),
                        s => s,
                    };
                    read.graph
                        .insert(&Triple::new(subject, t.predicate, t.object));
                }
            }
            Err(e) => eprintln!("shapes history {seq}.ttl: {e}"),
        }
    }
    files
}

/// The history of `folder`'s shapes as one graph, read whole (for tests and copies).
#[cfg(test)]
fn graph(folder: &Path) -> Graph {
    let mut read = Read {
        last: 0,
        graph: Graph::new(),
    };
    refresh(folder, &mut read);
    read.graph
}

/// What a shape is known by.
#[derive(Clone)]
struct Key {
    /// The shape's IRI; a blank property shape's node in its graph (not compared then).
    shape: NamedOrBlankNode,
    /// A blank property shape: its node shape, and its path (or, for two with the same path,
    /// its whole Turtle).
    of: Option<(NamedNode, String)>,
}

impl Key {
    fn id(&self) -> (String, String) {
        match (&self.shape, &self.of) {
            (_, Some((of, path))) => (of.as_str().to_owned(), path.clone()),
            (s, None) => (s.to_string(), String::new()),
        }
    }
}

struct ShapeChange {
    key: Key,
    change: &'static str,
    field: Option<NamedNode>,
    old: Option<Term>,
    new: Option<Term>,
}

/// The shapes of a layer: its IRI subjects, and the blank property shapes of its IRI shapes.
fn shapes_of(g: &Graph) -> BTreeMap<(String, String), Key> {
    let mut out = BTreeMap::new();
    let mut subjects: BTreeMap<String, NamedNode> = BTreeMap::new();
    for t in g {
        if let NamedOrBlankNodeRef::NamedNode(n) = t.subject {
            subjects.insert(n.as_str().to_owned(), n.into_owned());
        }
    }
    for s in subjects.into_values() {
        let key = Key {
            shape: s.clone().into(),
            of: None,
        };
        out.insert(key.id(), key);
        let mut by_path: BTreeMap<String, Vec<NamedOrBlankNode>> = BTreeMap::new();
        for p in g.objects_for_subject_predicate(&s, &sh("property")) {
            if let TermRef::BlankNode(b) = p {
                let path = match g.object_for_subject_predicate(b, &sh("path")) {
                    Some(TermRef::NamedNode(n)) => format!("<{}>", n.as_str()),
                    Some(other) => path_text(g, other),
                    None => String::new(),
                };
                by_path.entry(path).or_default().push(b.into_owned().into());
            }
        }
        for (path, nodes) in by_path {
            let many = nodes.len() > 1;
            for node in nodes {
                let id = if many {
                    format!("{path} {}", text(g, node.as_ref().into(), &mut Vec::new()))
                } else {
                    path.clone()
                };
                let key = Key {
                    shape: node,
                    of: Some((s.clone(), id)),
                };
                out.insert(key.id(), key);
            }
        }
    }
    out
}

/// A SHACL path node as a SPARQL path.
fn path_text(g: &Graph, path: TermRef<'_>) -> String {
    let wrap = |g: &Graph, p: TermRef<'_>| {
        let t = path_text(g, p);
        // A sequence or an alternative in another path is put in brackets.
        let joined = match p {
            TermRef::BlankNode(b) => {
                list(g, b.into()).is_some()
                    || g.object_for_subject_predicate(b, &sh("alternativePath"))
                        .is_some()
            }
            _ => false,
        };
        if joined { format!("({t})") } else { t }
    };
    match path {
        TermRef::NamedNode(n) => format!("<{}>", n.as_str()),
        TermRef::BlankNode(b) => {
            if let Some(items) = list(g, b.into()) {
                return items
                    .iter()
                    .map(|i| wrap(g, i.as_ref()))
                    .collect::<Vec<_>>()
                    .join("/");
            }
            let one = |name: &str| g.object_for_subject_predicate(b, &sh(name));
            if let Some(p) = one("inversePath") {
                format!("^{}", wrap(g, p))
            } else if let Some(p) = one("alternativePath") {
                match p {
                    TermRef::BlankNode(l) => list(g, l.into())
                        .unwrap_or_default()
                        .iter()
                        .map(|i| wrap(g, i.as_ref()))
                        .collect::<Vec<_>>()
                        .join("|"),
                    other => wrap(g, other),
                }
            } else if let Some(p) = one("zeroOrMorePath") {
                format!("{}*", wrap(g, p))
            } else if let Some(p) = one("oneOrMorePath") {
                format!("{}+", wrap(g, p))
            } else if let Some(p) = one("zeroOrOnePath") {
                format!("{}?", wrap(g, p))
            } else {
                text(g, path, &mut Vec::new())
            }
        }
        other => other.to_string(),
    }
}

/// The items of the RDF list at `node`, if it is one.
fn list(g: &Graph, node: NamedOrBlankNodeRef<'_>) -> Option<Vec<Term>> {
    let mut items = Vec::new();
    let mut at = node.into_owned();
    let mut seen = std::collections::HashSet::new();
    loop {
        if let NamedOrBlankNode::NamedNode(n) = &at
            && n.as_ref() == rdf::NIL
        {
            return Some(items);
        }
        if !seen.insert(at.clone()) {
            return None;
        }
        items.push(
            g.object_for_subject_predicate(&at, rdf::FIRST)?
                .into_owned(),
        );
        at = match g.object_for_subject_predicate(&at, rdf::REST)? {
            TermRef::NamedNode(n) => n.into_owned().into(),
            TermRef::BlankNode(b) => b.into_owned().into(),
            _ => return None,
        };
    }
}

/// A term as Turtle, blank nodes written out (`[ p o ; … ]`, lists as `( … )`) with their
/// predicates and objects in order: the same text for the same structure.
fn text(g: &Graph, term: TermRef<'_>, open: &mut Vec<BlankNode>) -> String {
    match term {
        TermRef::BlankNode(b) => {
            if open.iter().any(|o| o.as_ref() == b) {
                return "[]".to_owned();
            }
            if let Some(items) = list(g, b.into()) {
                open.push(b.into_owned());
                let inner: Vec<String> = items.iter().map(|i| text(g, i.as_ref(), open)).collect();
                open.pop();
                return format!("( {} )", inner.join(" "));
            }
            open.push(b.into_owned());
            let mut parts: Vec<String> = g
                .triples_for_subject(b)
                .map(|t| format!("{} {}", t.predicate, text(g, t.object, open)))
                .collect();
            open.pop();
            parts.sort();
            format!("[ {} ]", parts.join(" ; "))
        }
        // Numbers and booleans as Turtle writes them short.
        TermRef::Literal(l)
            if [xsd::INTEGER, xsd::DECIMAL, xsd::BOOLEAN].contains(&l.datatype()) =>
        {
            l.value().to_owned()
        }
        _ => term.to_string(),
    }
}

/// A shape's fields: each predicate (but `sh:property`) with its values, blank ones as text
/// literals; by the predicate's IRI.
type Fields = BTreeMap<String, (NamedNode, BTreeMap<String, Term>)>;

fn fields(g: &Graph, shape: &NamedOrBlankNode) -> Fields {
    let mut out = Fields::new();
    let property = sh("property");
    for t in g.triples_for_subject(shape) {
        if t.predicate == property.as_ref() {
            continue;
        }
        let value: Term = match t.object {
            TermRef::BlankNode(_) => {
                Literal::new_simple_literal(text(g, t.object, &mut Vec::new())).into()
            }
            other => other.into_owned(),
        };
        out.entry(t.predicate.as_str().to_owned())
            .or_insert_with(|| (t.predicate.into_owned(), BTreeMap::new()))
            .1
            .insert(value.to_string(), value);
    }
    out
}

/// A shape as Turtle (but its `sh:property`), for one added or removed.
fn shape_text(g: &Graph, shape: &NamedOrBlankNode) -> Term {
    let property = sh("property");
    let mut parts: Vec<String> = g
        .triples_for_subject(shape)
        .filter(|t| t.predicate != property.as_ref())
        .map(|t| format!("{} {}", t.predicate, text(g, t.object, &mut Vec::new())))
        .collect();
    parts.sort();
    Literal::new_simple_literal(match shape {
        NamedOrBlankNode::NamedNode(n) => format!("{n} {} .", parts.join(" ; ")),
        NamedOrBlankNode::BlankNode(_) => format!("[ {} ]", parts.join(" ; ")),
    })
    .into()
}

/// The shape and field changes from `before` to `after`, and whether there were more than
/// [`CAP`].
fn diff(before: &Graph, after: &Graph) -> (Vec<ShapeChange>, bool) {
    let old = shapes_of(before);
    let new = shapes_of(after);
    let mut out = Vec::new();
    let full = |out: &Vec<ShapeChange>| out.len() > CAP;
    for (id, key) in &old {
        if full(&out) {
            break;
        }
        if !new.contains_key(id) {
            out.push(ShapeChange {
                key: key.clone(),
                change: "removed",
                field: None,
                old: Some(shape_text(before, &key.shape)),
                new: None,
            });
        }
    }
    for (id, key) in &new {
        if full(&out) {
            break;
        }
        let Some(was) = old.get(id) else {
            out.push(ShapeChange {
                key: key.clone(),
                change: "added",
                field: None,
                old: None,
                new: Some(shape_text(after, &key.shape)),
            });
            continue;
        };
        let a = fields(before, &was.shape);
        let b = fields(after, &key.shape);
        let predicates: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
        let none = BTreeMap::new();
        for iri in predicates {
            let (pa, pb) = (a.get(iri), b.get(iri));
            let Some((p, _)) = pa.or(pb) else {
                continue;
            };
            let x = pa.map_or(&none, |f| &f.1);
            let y = pb.map_or(&none, |f| &f.1);
            if x.keys().eq(y.keys()) {
                continue;
            }
            if x.len() <= 1 && y.len() <= 1 {
                out.push(ShapeChange {
                    key: key.clone(),
                    change: "changed",
                    field: Some(p.clone()),
                    old: x.values().next().cloned(),
                    new: y.values().next().cloned(),
                });
                continue;
            }
            for (k, v) in x {
                if !y.contains_key(k) {
                    out.push(ShapeChange {
                        key: key.clone(),
                        change: "removed",
                        field: Some(p.clone()),
                        old: Some(v.clone()),
                        new: None,
                    });
                }
            }
            for (k, v) in y {
                if !x.contains_key(k) {
                    out.push(ShapeChange {
                        key: key.clone(),
                        change: "added",
                        field: Some(p.clone()),
                        old: None,
                        new: Some(v.clone()),
                    });
                }
            }
        }
    }
    let truncated = out.len() > CAP;
    out.truncate(CAP);
    (out, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(text: &str) -> Graph {
        let mut g = Graph::new();
        for t in RdfParser::from_format(RdfFormat::Turtle).for_slice(text.as_bytes()) {
            g.insert(&Triple::from(t.unwrap()));
        }
        g
    }

    const P: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://e/> . ";

    fn rows(before: &str, after: &str) -> Vec<String> {
        let (changes, _) = diff(&g(&format!("{P}{before}")), &g(&format!("{P}{after}")));
        changes
            .iter()
            .map(|c| {
                let shape = match (&c.key.shape, &c.key.of) {
                    (_, Some((of, path))) => format!("{of} {path}"),
                    (s, None) => s.to_string(),
                };
                let field = c.field.as_ref().map(|f| f.as_str().replace(SH, "sh:"));
                let value = |v: &Option<Term>| match (c.field.is_some(), v) {
                    (true, Some(v)) => v.to_string(),
                    _ => "-".to_owned(),
                };
                format!(
                    "{shape} {} {} {} {}",
                    c.change,
                    field.unwrap_or_else(|| "-".to_owned()),
                    value(&c.old),
                    value(&c.new)
                )
                .replace("http://e/", "ex:")
            })
            .collect()
    }

    #[test]
    fn multi_valued_fields_and_lists() {
        let before = "ex:S a sh:NodeShape ; sh:targetClass ex:A , ex:B ;
            sh:property [ sh:path ex:k ; sh:in ( 1 2 ) ] .";
        let after = "ex:S a sh:NodeShape ; sh:targetClass ex:A , ex:C ;
            sh:property [ sh:path ex:k ; sh:in ( 1 3 ) ] .";
        assert_eq!(
            rows(before, after),
            [
                "<ex:S> removed sh:targetClass <ex:B> -",
                "<ex:S> added sh:targetClass - <ex:C>",
                "<ex:S> <ex:k> changed sh:in \"( 1 2 )\" \"( 1 3 )\"",
            ]
        );
        // The same structure written otherwise: no change.
        let same = "ex:S sh:property [ sh:in ( 1 2 ) ; sh:path ex:k ] ;
            sh:targetClass ex:B , ex:A ; a sh:NodeShape .";
        assert!(rows(before, same).is_empty());
    }

    #[test]
    fn complex_paths_and_twins() {
        let before = "ex:S sh:property [ sh:path ( ex:a [ sh:inversePath ex:b ] ) ] ,
            [ sh:path ex:c ; sh:minCount 1 ] , [ sh:path ex:c ; sh:maxCount 1 ] .";
        let after =
            "ex:S sh:property [ sh:path ( ex:a [ sh:inversePath ex:b ] ) ; sh:minCount 1 ] ,
            [ sh:path ex:c ; sh:minCount 1 ] , [ sh:path ex:c ; sh:maxCount 2 ] .";
        let r = rows(before, after);
        assert!(
            r.contains(
                &"<ex:S> <ex:a>/^<ex:b> changed sh:minCount - \"1\"^^<http://www.w3.org/2001/XMLSchema#integer>"
                    .to_owned()
            ),
            "{r:#?}"
        );
        // Two with one path: the changed one removed and added.
        assert_eq!(
            r.iter().filter(|r| r.contains(" removed - ")).count(),
            1,
            "{r:#?}"
        );
        assert_eq!(
            r.iter().filter(|r| r.contains(" added - ")).count(),
            1,
            "{r:#?}"
        );
        assert_eq!(r.len(), 3, "{r:#?}");
    }

    #[test]
    fn a_copy_of_the_shapes_folder_carries_the_history() {
        let dir = tripletrail_testdir::tempdir("shapes-history-copy");
        let folder = dir.join("shapes");
        let after = g(&format!("{P}ex:S a sh:NodeShape ."));
        record(
            &folder,
            Change::new("files", Some("https://example.org/people/a")),
            &Graph::new(),
            &after,
            Made::Version {
                made: 1,
                from: None,
            },
        );
        let copy = dir.join("copy");
        crate::shapes::copy_folder(&folder, &copy).unwrap();
        let history = graph(&copy);
        assert_eq!(history.len(), graph(&folder).len());
        assert_eq!(history.len(), 12);
        assert!(history.iter().any(|t| t.object.to_string() == "\"files\""));
    }

    #[test]
    fn a_query_reads_the_history_only_when_it_can_reach_it() {
        assert!(!reaches("SELECT * { ?s ?p ?o }"));
        assert!(!reaches(
            "SELECT * { GRAPH <urn:tripletrail:shapes:local> { ?s ?p ?o } }"
        ));
        assert!(reaches(
            "SELECT * { GRAPH <urn:tripletrail:shapes:history> { ?s ?p ?o } }"
        ));
        assert!(reaches(
            "PREFIX s: <urn:tripletrail:shapes:> SELECT * { GRAPH s:history { ?s ?p ?o } }"
        ));
        assert!(reaches("select * { graph ?g { ?s ?p ?o } }"));
        assert!(reaches(
            "SELECT * FROM NAMED <urn:x> { GRAPH $g { ?s ?p ?o } }"
        ));
    }

    #[test]
    fn only_new_records_are_read_again() {
        let dir = tripletrail_testdir::tempdir("shapes-history-read");
        let folder = dir.join("shapes");
        let write = |n: u64| {
            record(
                &folder,
                Change::new("files", None),
                &Graph::new(),
                &g(&format!("{P}ex:S{n} a sh:NodeShape .")),
                Made::Version {
                    made: n,
                    from: None,
                },
            )
        };
        let mut read = Read {
            last: 0,
            graph: Graph::new(),
        };
        for n in 1..=3 {
            write(n);
        }
        assert_eq!(refresh(&folder, &mut read), 3);
        assert_eq!(refresh(&folder, &mut read), 0);
        write(4);
        assert_eq!(refresh(&folder, &mut read), 1);
        assert_eq!(read.graph.len(), graph(&folder).len());
    }

    #[test]
    fn exactly_cap_changes_are_not_truncated() {
        let shapes: String = (0..CAP)
            .map(|i| format!("ex:S{i} a sh:NodeShape . "))
            .collect();
        let (changes, truncated) = diff(&Graph::new(), &g(&format!("{P}{shapes}")));
        assert_eq!((changes.len(), truncated), (CAP, false));
        let (changes, truncated) = diff(
            &Graph::new(),
            &g(&format!("{P}{shapes} ex:More a sh:NodeShape .")),
        );
        assert_eq!((changes.len(), truncated), (CAP, true));
    }
}
