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
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use tripletrail::oxigraph::io::{RdfFormat, RdfParser, RdfSerializer};
use tripletrail::oxigraph::model::vocab::{rdf, rdfs, xsd};
use tripletrail::oxigraph::model::{
    BlankNode, Graph, Literal, NamedNode, NamedOrBlankNode, NamedOrBlankNodeRef, Term, TermRef,
    Triple, TripleRef,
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
        // A property shape with an IRI is said to be of its node shape too, so that the node
        // shape's history lists it (#1349).
        let owned = match (&c.key.of, &c.key.shape) {
            (Some(of), _) => Some(of.clone()),
            (None, NamedOrBlankNode::NamedNode(shape)) => {
                owner(after, shape).or_else(|| owner(before, shape))
            }
            _ => None,
        };
        if let Some((of, path)) = owned {
            add(tts("of"), of.into());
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

/// The node shape a property shape with an IRI belongs to, and its path as a SPARQL path:
/// the node shape that names it with `sh:property` in `g`, else the one its generated IRI
/// names (`urn:tripletrail:shape:<class>:<property>`: a refined copy is not linked in the own
/// layer). None for a node shape.
fn owner(g: &Graph, shape: &NamedNode) -> Option<(NamedNode, String)> {
    let path = || match g.object_for_subject_predicate(shape, &sh("path")) {
        Some(TermRef::NamedNode(n)) => Some(format!("<{}>", n.as_str())),
        Some(other) => Some(path_text(g, other)),
        None => None,
    };
    let linked = g
        .subjects_for_predicate_object(&sh("property"), shape)
        .find_map(|s| match s {
            NamedOrBlankNodeRef::NamedNode(n) => Some(n.into_owned()),
            NamedOrBlankNodeRef::BlankNode(_) => None,
        });
    if let Some(node) = linked {
        return Some((node, path().unwrap_or_default()));
    }
    const GENERATED: &str = "urn:tripletrail:shape:";
    let (class, property) = shape.as_str().strip_prefix(GENERATED)?.split_once(':')?;
    let property = percent_decode(property)?;
    Some((
        NamedNode::new(format!("{GENERATED}{class}")).ok()?,
        path().unwrap_or_else(|| format!("<{property}>")),
    ))
}

/// Undoes the generated shapes' percent-encoding.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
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

/// The history of a dataset's shapes folder read so far: the last record read, and the records
/// as one graph. A query reads only the records written since (#1347 review). It belongs to the
/// dataset's entry (`ReaderCaches::history`, #1445): dropped with it and counted in its memory.
/// The graph is shared, so queries read it at once without waiting on each other; new records
/// go into a copy when a query still reads the old one.
#[derive(Default)]
pub(crate) struct Read {
    folder: PathBuf,
    last: u64,
    graph: Arc<Graph>,
    bytes: usize,
}

impl Read {
    /// Roughly the bytes the graph holds.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }
}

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
/// only the records written since the last call into `read` (the dataset's). A record that
/// cannot be read is left out. `read` is held only while new records are read, not while `f`
/// runs.
pub(crate) fn with_graph<R>(
    read: &Mutex<Option<Read>>,
    folder: &Path,
    f: impl FnOnce(&Graph) -> R,
) -> R {
    let graph = {
        let mut read = read.lock().unwrap_or_else(PoisonError::into_inner);
        let read = match &mut *read {
            Some(r) if r.folder == folder => r,
            other => other.insert(Read {
                folder: folder.to_path_buf(),
                ..Read::default()
            }),
        };
        refresh(folder, read);
        Arc::clone(&read.graph)
    };
    f(&graph)
}

/// Reads the records after `read.last` into `read.graph`, or all of them again when the folder
/// holds fewer than were read (it was replaced). Answers how many files it read.
fn refresh(folder: &Path, read: &mut Read) -> usize {
    let dir = folder.join(FOLDER);
    let seqs = sequence(&dir);
    if seqs.last().copied().unwrap_or(0) < read.last {
        read.last = 0;
        read.graph = Arc::default();
        read.bytes = 0;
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
                    let t = Triple::new(subject, t.predicate, t.object);
                    if Arc::make_mut(&mut read.graph).insert(&t) {
                        read.bytes += triple_bytes(&t);
                    }
                }
            }
            Err(e) => eprintln!("shapes history {seq}.ttl: {e}"),
        }
    }
    files
}

/// Roughly the heap a triple takes in a graph: its terms' text and the graph's index entries.
fn triple_bytes(t: &Triple) -> usize {
    let term = |s: &str| s.len() + 32;
    3 * 64 + term(&t.subject.to_string()) + term(t.predicate.as_str()) + term(&t.object.to_string())
}

/// The history of `folder`'s shapes as one graph, read whole (for tests and copies).
#[cfg(test)]
fn graph(folder: &Path) -> Graph {
    let mut read = Read::default();
    refresh(folder, &mut read);
    Arc::unwrap_or_clone(read.graph)
}

/// Changes listed in one answer at most.
pub(crate) const MAX_LIMIT: usize = 500;

/// `GET …/shapes/history` (#1348): the writes, newest first, at most `limit` of them before
/// `before` (a sequence number), only those that changed `shape` (or one of its property
/// shapes) when given. `more` says whether older ones are left.
pub(crate) fn listed(
    read: &Mutex<Option<Read>>,
    folder: &Path,
    shape: Option<&str>,
    limit: usize,
    before: Option<u64>,
) -> serde_json::Value {
    use serde_json::json;
    // From the records read so far (one graph per folder), not every file again on each
    // request: the Shapes page asks this for each shape it shows (#1349).
    let seqs = sequence(&folder.join(FOLDER));
    with_graph(read, folder, |g| {
        let mut changes = Vec::new();
        let mut more = false;
        for seq in seqs.into_iter().rev() {
            if before.is_some_and(|b| seq >= b) {
                continue;
            }
            let Some(entry) = entry(g, seq, shape) else {
                continue;
            };
            if changes.len() == limit {
                more = true;
                break;
            }
            changes.push(entry);
        }
        json!({ "changes": changes, "more": more })
    })
}

/// A term as JSON: an IRI or a literal's value.
fn value_of(t: TermRef<'_>) -> serde_json::Value {
    match t {
        TermRef::NamedNode(n) => n.as_str().into(),
        TermRef::Literal(l) => l.value().into(),
        other => other.to_string().into(),
    }
}

/// One write's record as JSON, or none when `shape` is given and it did not change it.
fn entry(g: &Graph, seq: u64, shape: Option<&str>) -> Option<serde_json::Value> {
    use serde_json::{Map, Value, json};
    let activity = NamedNode::new_unchecked(format!("urn:tripletrail:shapes:change:{seq}"));
    let one = |p: &NamedNode| g.object_for_subject_predicate(&activity, p);
    let number = |t: Option<TermRef<'_>>, prefix: &str| {
        t.and_then(|t| match t {
            TermRef::NamedNode(n) => n.as_str().strip_prefix(prefix)?.parse::<u64>().ok(),
            _ => None,
        })
    };
    const VERSION: &str = "urn:tripletrail:shapes:version:";
    const PACK: &str = "urn:tripletrail:shapes:pack:";
    // The shapes changed, by shape (or node shape and path), in the file's order of keys.
    let mut shapes: BTreeMap<(String, String, String), Map<String, Value>> = BTreeMap::new();
    // A record that could not be read has no activity: it is left out.
    one(&tts("changeKind"))?;
    let change_type = tts("ShapeChange");
    let made_by = prov("wasGeneratedBy");
    // From the activity to its changes: the graph holds every record's, and going through all
    // of them for each record listed would grow with the square of the history.
    for node in g
        .subjects_for_predicate_object(&made_by, &activity)
        .filter(|n| g.contains(TripleRef::new(*n, rdf::TYPE, change_type.as_ref())))
    {
        let get = |p: &str| g.object_for_subject_predicate(node, &tts(p));
        let text = |p: &str| {
            get(p)
                .map(value_of)
                .and_then(|v| v.as_str().map(str::to_owned))
        };
        let key = (
            text("shape").unwrap_or_default(),
            text("of").unwrap_or_default(),
            text("path").unwrap_or_default(),
        );
        let change = text("change").unwrap_or_default();
        let item = shapes.entry(key.clone()).or_insert_with(|| {
            let mut m = Map::new();
            for (name, v) in [("shape", &key.0), ("of", &key.1), ("path", &key.2)] {
                if !v.is_empty() {
                    m.insert(name.to_owned(), v.clone().into());
                }
            }
            m.insert("change".to_owned(), "changed".into());
            m
        });
        match get("field") {
            Some(field) => {
                let mut f = Map::new();
                f.insert("field".to_owned(), value_of(field));
                f.insert("change".to_owned(), change.into());
                if let Some(old) = get("oldValue") {
                    f.insert("old".to_owned(), value_of(old));
                }
                if let Some(new) = get("newValue") {
                    f.insert("new".to_owned(), value_of(new));
                }
                if let Some(fields) = item
                    .entry("fields")
                    .or_insert_with(|| Value::Array(Vec::new()))
                    .as_array_mut()
                {
                    fields.push(Value::Object(f));
                }
            }
            None => {
                item.insert("change".to_owned(), change.into());
                if let Some(t) = get("oldValue").or_else(|| get("newValue")) {
                    item.insert("turtle".to_owned(), value_of(t));
                }
            }
        }
    }
    if let Some(shape) = shape
        && !shapes.keys().any(|(s, of, _)| s == shape || of == shape)
    {
        return None;
    }
    let mut shapes: Vec<Value> = shapes
        .into_values()
        .map(|mut m| {
            if let Some(Value::Array(fields)) = m.get_mut("fields") {
                fields.sort_by_key(|f| f["field"].as_str().unwrap_or_default().to_owned());
            }
            Value::Object(m)
        })
        .collect();
    // Node shapes before their property shapes, each in IRI order.
    shapes.sort_by_key(|s| {
        (
            s["shape"]
                .as_str()
                .or(s["of"].as_str())
                .unwrap_or_default()
                .to_owned(),
            s.get("of").is_some(),
            s["path"].as_str().unwrap_or_default().to_owned(),
        )
    });
    if let Some(shape) = shape {
        shapes.retain(|s| s["shape"] == shape || s["of"] == shape);
    }
    let mut out = json!({
        "seq": seq,
        "at": one(&prov("endedAtTime")).map(value_of),
        "by": one(&prov("wasAssociatedWith")).map(value_of),
        "kind": one(&tts("changeKind")).map(value_of),
        "note": one(&rdfs::COMMENT.into_owned()).map(value_of),
        "shapes": shapes,
    });
    let generated = one(&prov("generated"));
    if let Some(v) = number(generated, VERSION) {
        out["version"] = v.into();
        out["from"] = number(one(&prov("used")), VERSION).into();
    }
    if let Some(TermRef::NamedNode(n)) = generated
        && let Some(label) = n.as_str().strip_prefix(PACK)
    {
        out["pack"] = label.into();
    }
    if let Some(TermRef::NamedNode(n)) = one(&prov("invalidated"))
        && let Some(label) = n.as_str().strip_prefix(PACK)
    {
        out["pack"] = label.into();
        out["removed"] = true.into();
    }
    if let Some(v) = number(one(&tts("restored")), VERSION) {
        out["restored"] = v.into();
    }
    if one(&tts("truncated")).is_some() {
        out["truncated"] = true.into();
    }
    Some(out)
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
    fn a_property_shape_with_an_iri_is_listed_under_its_node_shape() {
        let dir = tripletrail_testdir::tempdir("shapes-history-owner");
        let folder = dir.join("shapes");
        // A refined copy of a generated property shape is not linked to its node shape in the
        // own layer: its IRI names it. One linked with sh:property is found by the link.
        let node = "urn:tripletrail:shape:https%3A%2F%2Fx%23Section";
        let prop = format!("{node}:https%3A%2F%2Fx%23maxSpeed");
        let after = g(&format!(
            "{P}<{prop}> sh:name \"Max speed\" .
            ex:S sh:property ex:S-gauge . ex:S-gauge sh:path ex:gauge ; sh:minCount 1 ."
        ));
        record(
            &folder,
            Change::new("edit", None),
            &Graph::new(),
            &after,
            Made::Version {
                made: 1,
                from: None,
            },
        );
        let answer = listed(&Mutex::new(None), &folder, Some(node), 10, None);
        let shapes = &answer["changes"][0]["shapes"];
        assert_eq!(shapes[0]["shape"], prop.as_str(), "{answer:#}");
        assert_eq!(shapes[0]["of"], node, "{answer:#}");
        assert_eq!(shapes[0]["path"], "<https://x#maxSpeed>", "{answer:#}");
        let answer = listed(&Mutex::new(None), &folder, Some("http://e/S"), 10, None);
        let gauge = answer["changes"][0]["shapes"]
            .as_array()
            .and_then(|a| a.iter().find(|s| s["shape"] == "http://e/S-gauge"))
            .cloned();
        assert_eq!(
            gauge.as_ref().map(|s| s["path"].clone()),
            Some("<http://e/gauge>".into()),
            "{answer:#}"
        );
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
        let mut read = Read::default();
        for n in 1..=3 {
            write(n);
        }
        assert_eq!(refresh(&folder, &mut read), 3);
        assert_eq!(refresh(&folder, &mut read), 0);
        write(4);
        assert_eq!(refresh(&folder, &mut read), 1);
        assert_eq!(read.graph.len(), graph(&folder).len());
    }

    /// Two queries on the history read it at once (#1445): one that is still reading does not
    /// hold up the next, and a record written meanwhile goes into a copy.
    #[test]
    fn queries_on_the_history_do_not_wait_on_each_other() {
        let dir = tripletrail_testdir::tempdir("shapes-history-shared");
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
        write(1);
        let read = Mutex::new(None);
        let (reading, started) = std::sync::mpsc::channel();
        let (done, finish) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let (read, folder) = (&read, &folder);
            let first = scope.spawn(move || {
                with_graph(read, folder, |g| {
                    reading.send(()).unwrap();
                    // Holds the graph until the second query is over.
                    finish
                        .recv_timeout(std::time::Duration::from_secs(10))
                        .expect("the second query waited on the first");
                    g.len()
                })
            });
            started.recv().unwrap();
            write(2);
            let second = with_graph(read, folder, Graph::len);
            done.send(()).unwrap();
            let first = first.join().unwrap();
            assert!(second > first, "{second} > {first}");
        });
        let bytes = read.lock().unwrap().as_ref().map_or(0, Read::bytes);
        assert!(bytes > 0);
        assert_eq!(with_graph(&read, &folder, Graph::len), graph(&folder).len());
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
