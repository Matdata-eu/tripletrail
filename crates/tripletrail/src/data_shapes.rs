//! The SHACL shapes the data holds (#1482, DR 0019): node shapes in any graph of the dataset,
//! read in place as a layer of shapes, through the caller's view, and kept per store
//! generation like the profile.

use crate::{Engine, Error, ReadableGraphs, RowRules};
use oxigraph::model::vocab::rdf;
use oxigraph::model::{
    Graph, GraphName, NamedNode, NamedNodeRef, NamedOrBlankNode, NamedOrBlankNodeRef, Quad, Term,
    TermRef, Triple,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use tripletrail_store::{DatasetError, Snapshot};

const SH: &str = "http://www.w3.org/ns/shacl#";

/// The most node shapes read from the data; past it, the first by IRI.
pub const MAX_DATA_SHAPES: usize = 5_000;

/// The most triples read for them, a guard against a node shape that reaches far.
const MAX_TRIPLES: usize = 500_000;

/// Data shapes of sets of readable graphs kept.
const VIEWS_KEPT: usize = 16;

/// The shapes the data holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DataShapes {
    /// The node shapes and what they reach, merged over the graphs (RDF union).
    pub graph: Graph,
    /// The graphs each named node shape is in (`None`: the default graph).
    pub homes: BTreeMap<NamedNode, BTreeSet<Option<NamedNode>>>,
    /// The profiles the graphs declare (`a tts:Profile`) or `graph` puts a shape in
    /// (`tts:inProfile`) (#1922).
    pub profiles: BTreeSet<NamedNode>,
    /// Node shapes found, before the cap.
    pub found: usize,
    /// Whether the cap left some out.
    pub cut: bool,
    /// The store generation they were read at, when the store has one.
    pub generation: Option<u64>,
}

impl DataShapes {
    /// Whether the data holds no shapes.
    pub fn is_empty(&self) -> bool {
        self.graph.is_empty()
    }
}

type Kept = (u64, Arc<DataShapes>);

/// Data shapes kept: the whole dataset's, and per view.
#[derive(Default)]
pub(crate) struct Cache {
    kept: Mutex<HashMap<Option<u64>, Kept>>,
    /// The layers being read, each by one caller (#1533): another caller who asks for the
    /// same one after a write waits for it rather than reading it a second time beside it.
    making: Mutex<HashMap<Making, Arc<Mutex<()>>>>,
    /// Layers read (not answered from those kept), for tests.
    made: std::sync::atomic::AtomicU64,
}

/// A layer being read: the store generation and the view's fingerprint.
type Making = (u64, Option<u64>);

/// A layer being read (#1533): taken off [`Cache::making`] when its reader is done, whether
/// it kept one or not.
struct Listed<'a> {
    cache: &'a Cache,
    key: Making,
    turn: Arc<Mutex<()>>,
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        let mut making = lock(&self.cache.making);
        if making
            .get(&self.key)
            .is_some_and(|t| Arc::ptr_eq(t, &self.turn))
        {
            making.remove(&self.key);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The most triples of one shape read to change it.
const MAX_SHAPE_TRIPLES: usize = 20_000;

/// Other shapes named for a shared node, at most.
const SHARERS_NAMED: usize = 5;

/// One node shape as one graph of the data holds it (#1512): what a change of it starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataShape {
    /// The graph (`None`: the default graph).
    pub graph: Option<NamedNode>,
    /// The shape's triples and those of what it reaches, in that graph alone.
    pub triples: Graph,
    /// The nodes it reaches that another shape reaches too, with the subjects that link to
    /// them: a change leaves their triples alone.
    pub shared: HashMap<NamedOrBlankNode, BTreeSet<String>>,
}

/// Predicates whose named objects are shapes too.
const SHAPE_LINKS: [&str; 7] = [
    "property",
    "node",
    "qualifiedValueShape",
    "and",
    "or",
    "xone",
    "not",
];

impl Engine {
    /// The node shapes in the `readable` graphs (every graph without), as `rows` lets a caller
    /// see them, with what they reach through blank nodes, lists and shape links. Kept until
    /// the data changes, per view.
    pub fn data_shapes_of(
        &self,
        readable: Option<&ReadableGraphs>,
        rows: Option<&RowRules>,
    ) -> Result<Arc<DataShapes>, Error> {
        let view = rows.map(|rules| self.row_view(rules)).transpose()?;
        let generation = match (&view, self.store()) {
            (Some(view), _) => view.generation(),
            (None, tripletrail_store::Dataset::TripleTrail(store)) => Some(store.generation()),
            (None, tripletrail_store::Dataset::Oxigraph(_)) => None,
        };
        let fingerprint = match (readable, rows) {
            (None, None) => None,
            (r, rows) => {
                use std::hash::{Hash, Hasher};
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                r.map(ReadableGraphs::fingerprint).hash(&mut hasher);
                rows.map(RowRules::fingerprint).hash(&mut hasher);
                Some(hasher.finish())
            }
        };
        let cache = &self.profile.data_shapes;
        let hit = || {
            let generation = generation?;
            let kept = lock(&cache.kept);
            let (g, shapes) = kept.get(&fingerprint)?;
            (*g == generation).then(|| Arc::clone(shapes))
        };
        if let Some(shapes) = hit() {
            return Ok(shapes);
        }
        // One caller reads a layer at a time (#1533), as for the profile (#1468): a second
        // waits for the first, then finds it kept, or reads it itself when the first did not
        // keep one.
        let turn = generation.map(|g| {
            let key = (g, fingerprint);
            (key, Arc::clone(lock(&cache.making).entry(key).or_default()))
        });
        // Declared in this order, the turn is given up before it is taken off the list.
        let _listed = turn.as_ref().map(|(key, t)| Listed {
            cache,
            key: *key,
            turn: Arc::clone(t),
        });
        let _turn = turn.as_ref().map(|(_, t)| lock(t));
        if turn.is_some()
            && let Some(shapes) = hit()
        {
            return Ok(shapes);
        }
        cache
            .made
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut shapes = Reader {
            engine: self,
            view: view.as_ref(),
            readable,
        }
        .read()?;
        shapes.generation = generation;
        let shapes = Arc::new(shapes);
        if let Some(generation) = generation {
            let mut kept = lock(&cache.kept);
            if kept.len() >= VIEWS_KEPT && !kept.contains_key(&fingerprint) {
                kept.clear();
            }
            kept.insert(fingerprint, (generation, Arc::clone(&shapes)));
        }
        Ok(shapes)
    }

    /// Data shape layers read, not answered from those kept (for tests).
    pub fn data_shapes_made(&self) -> u64 {
        self.profile
            .data_shapes
            .made
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// The graph of a quad as [`DataShapes::homes`] names it.
fn home(graph: &GraphName) -> Option<&NamedNode> {
    match graph {
        GraphName::NamedNode(g) if g.as_str() != tripletrail_store::STORED_DEFAULT_GRAPH => Some(g),
        _ => None,
    }
}

/// `shape` as `graph` holds it in `view`; `None` when it reaches too far to be changed.
fn shape_in(
    view: &Snapshot,
    shape: &NamedNode,
    graph: Option<&NamedNode>,
    readable: Option<&ReadableGraphs>,
) -> Option<DataShape> {
    let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
    let links: HashSet<NamedNode> = SHAPE_LINKS.iter().map(|l| sh(l)).collect();
    let root = NamedOrBlankNode::from(shape.clone());
    let follow = |p: NamedNodeRef<'_>, o: TermRef<'_>| match o {
        TermRef::BlankNode(b) => Some(NamedOrBlankNode::from(b.into_owned())),
        TermRef::NamedNode(n) if links.contains(&p.into_owned()) => {
            Some(NamedOrBlankNode::from(n.into_owned()))
        }
        _ => None,
    };
    let mut triples = Graph::new();
    let mut reached = HashSet::from([root.clone()]);
    let mut queue = VecDeque::from([root.clone()]);
    while let Some(node) = queue.pop_front() {
        for q in view.quads_for_pattern(Some(node.as_ref()), None, None, None) {
            if home(&q.graph_name) != graph {
                continue;
            }
            if let Some(next) = follow(q.predicate.as_ref(), q.object.as_ref())
                && reached.insert(next.clone())
            {
                queue.push_back(next);
            }
            triples.insert(&Triple::new(q.subject, q.predicate, q.object));
        }
        if triples.len() > MAX_SHAPE_TRIPLES {
            return None;
        }
    }
    // Another shape reaches a node when something outside this shape links to it, or a named
    // shape this one reaches does (`sh:node` to a shape with the same property shape).
    let mut shared: HashMap<NamedOrBlankNode, BTreeSet<String>> = HashMap::new();
    for node in reached.iter().filter(|n| **n != root) {
        let object = Term::from(node.clone());
        let property =
            triples.contains(&Triple::new(shape.clone(), sh("property"), object.clone()));
        for q in view.quads_for_pattern(None, None, Some(object.as_ref()), None) {
            let other = !reached.contains(&q.subject)
                || (property
                    && q.subject != root
                    && matches!(q.subject, NamedOrBlankNode::NamedNode(_)));
            if other
                && follow(q.predicate.as_ref(), q.object.as_ref()).is_some()
                && readable.is_none_or(|r| r.contains(q.graph_name.as_ref()))
            {
                let by = shared.entry(node.clone()).or_default();
                by.insert(match &q.subject {
                    NamedOrBlankNode::NamedNode(n) => n.as_str().to_owned(),
                    blank => blank.to_string(),
                });
                if by.len() >= SHARERS_NAMED {
                    break;
                }
            }
        }
    }
    // What a shared node reaches is shared with it.
    let mut queue: VecDeque<NamedOrBlankNode> = shared.keys().cloned().collect();
    while let Some(node) = queue.pop_front() {
        let by = shared[&node].clone();
        for t in triples.triples_for_subject(&node) {
            if let Some(next) = follow(t.predicate, t.object)
                && next != root
                && !shared.contains_key(&next)
            {
                shared.insert(next.clone(), by.clone());
                queue.push_back(next);
            }
        }
    }
    Some(DataShape {
        graph: graph.cloned(),
        triples,
        shared,
    })
}

impl Engine {
    /// `shape` as `graph` (`None`: the default graph) holds it now, to change it with
    /// [`Engine::change_data_shape`]. Of the subjects that share a part of it, those in a graph
    /// outside `readable` are left out. Only on the tripletrail store.
    pub fn data_shape_in(
        &self,
        shape: &NamedNode,
        graph: Option<&NamedNode>,
        readable: Option<&ReadableGraphs>,
    ) -> Result<DataShape, Error> {
        shape_in(&self.shape_store()?.snapshot(), shape, graph, readable).ok_or_else(|| {
            Error::Request(format!(
                "{shape} reaches more than {MAX_SHAPE_TRIPLES} triples: change it by writing the data"
            ))
        })
    }

    /// Takes `removed` from the graph of `was` and adds `added` to it in one commit, if that
    /// graph still holds `shape` as `was` says; else changes nothing and gives `false`.
    /// `readable` is the one `was` was read with.
    pub fn change_data_shape(
        &self,
        shape: &NamedNode,
        was: &DataShape,
        readable: Option<&ReadableGraphs>,
        removed: &[Triple],
        added: &[Triple],
    ) -> Result<bool, Error> {
        let graph = was
            .graph
            .clone()
            .map_or(GraphName::DefaultGraph, GraphName::NamedNode);
        let mut _reading = None;
        let _limit = self.limit_check();
        let (same, changes) = self
            .shape_store()?
            .transaction_with_changes(|t| {
                _reading = self.reading();
                // Under the writer lock: nothing changes between this check and the commit.
                let now = shape_in(&t.base_view(), shape, was.graph.as_ref(), readable);
                if now.as_ref() != Some(was) {
                    return Ok::<_, tripletrail_store::StoreError>(false);
                }
                for triple in removed {
                    t.remove(&triple.clone().in_graph(graph.clone()));
                }
                for triple in added {
                    t.insert(&triple.clone().in_graph(graph.clone()));
                }
                Ok(true)
            })
            .map_err(DatasetError::from)?;
        self.refresh_changes(&changes);
        Ok(same)
    }

    fn shape_store(&self) -> Result<&tripletrail_store::Store, Error> {
        match self.store() {
            tripletrail_store::Dataset::TripleTrail(store) => Ok(store),
            tripletrail_store::Dataset::Oxigraph(_) => Err(Error::Request(
                "Changing a shape in the data needs the tripletrail store".to_owned(),
            )),
        }
    }
}

impl Engine {
    /// The shapes that `view` holds, every graph read: for the check of a write, whose views no
    /// cache keeps. It stops with this engine's token.
    pub(crate) fn data_shapes_in(&self, view: &Snapshot) -> Result<DataShapes, Error> {
        Reader {
            engine: self,
            view: Some(view),
            readable: None,
        }
        .read()
    }
}

/// Tells whether a changed quad may change the shapes that the data holds.
pub(crate) struct Watch {
    /// The nodes whose triples were read, and those that would be if they had any.
    nodes: HashSet<Term>,
}

impl Watch {
    pub(crate) fn new(shapes: &DataShapes) -> Self {
        let followed: HashSet<NamedNode> = SHAPE_LINKS
            .iter()
            .chain(&["sparql", "target", "prefixes"])
            .map(|l| NamedNode::new_unchecked(format!("{SH}{l}")))
            .chain([NamedNode::new_unchecked(
                "http://www.w3.org/2002/07/owl#imports",
            )])
            .collect();
        let mut nodes = HashSet::new();
        for t in shapes.graph.iter() {
            nodes.insert(t.subject.into_owned().into());
            if matches!(t.object, TermRef::BlankNode(_))
                || (matches!(t.object, TermRef::NamedNode(_))
                    && followed.contains(&t.predicate.into_owned()))
            {
                nodes.insert(t.object.into_owned());
            }
        }
        Self { nodes }
    }

    /// Whether a quad with `predicate` may make its subject a node shape, whatever it is, when
    /// its object is the one given, if any.
    pub(crate) fn declares(predicate: &NamedNode) -> Option<Option<Term>> {
        let sh = |local: &str| predicate.as_str().strip_prefix(SH) == Some(local);
        if sh("targetClass") || sh("property") {
            return Some(None);
        }
        (predicate.as_ref() == rdf::TYPE)
            .then(|| Some(NamedNode::new_unchecked(format!("{SH}NodeShape")).into()))
    }

    /// Whether the triples of `subject` are part of the shapes.
    pub(crate) fn holds(&self, subject: &Term) -> bool {
        self.nodes.contains(subject)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

struct Reader<'a> {
    engine: &'a Engine,
    view: Option<&'a Snapshot>,
    readable: Option<&'a ReadableGraphs>,
}

impl Reader<'_> {
    /// The quads matching a pattern in the graphs read.
    fn quads(
        &self,
        subject: Option<NamedOrBlankNodeRef<'_>>,
        predicate: Option<NamedNodeRef<'_>>,
        object: Option<TermRef<'_>>,
    ) -> Box<dyn Iterator<Item = Result<Quad, Error>> + '_> {
        let readable = self.readable;
        let quads: Box<dyn Iterator<Item = Result<Quad, Error>>> = match self.view {
            Some(view) => Box::new(
                view.quads_for_pattern(subject, predicate, object, None)
                    .map(Ok),
            ),
            None => Box::new(
                self.engine
                    .store()
                    .quads_for_pattern(subject, predicate, object, None)
                    .map(|q| q.map_err(Error::from)),
            ),
        };
        Box::new(quads.filter(move |q| match (q, readable) {
            (Ok(q), Some(r)) => r.contains(q.graph_name.as_ref()),
            _ => true,
        }))
    }

    fn check(&self) -> Result<(), Error> {
        if self.engine.is_cancelled() {
            Err(oxigraph::sparql::QueryEvaluationError::Cancelled.into())
        } else {
            Ok(())
        }
    }

    fn read(&self) -> Result<DataShapes, Error> {
        let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
        let node_shape: Term = sh("NodeShape").into();
        // Node shapes as `shapes::node_shapes` finds them, with the graphs they are in.
        let mut found: HashMap<NamedOrBlankNode, HashSet<GraphName>> = HashMap::new();
        let mut add = |q: Quad| {
            found.entry(q.subject).or_default().insert(q.graph_name);
        };
        for q in self.quads(None, Some(rdf::TYPE), Some(node_shape.as_ref())) {
            add(q?);
        }
        for p in [sh("targetClass"), sh("property")] {
            for (i, q) in self.quads(None, Some(p.as_ref()), None).enumerate() {
                if i % 4096 == 0 {
                    self.check()?;
                }
                add(q?);
            }
        }
        let total = found.len();
        // Named shapes first by IRI, then blank ones; past the cap, the first.
        let mut shapes: Vec<(NamedOrBlankNode, HashSet<GraphName>)> = found.into_iter().collect();
        shapes.sort_by(|a, b| {
            let blank = |n: &NamedOrBlankNode| matches!(n, NamedOrBlankNode::BlankNode(_));
            blank(&a.0)
                .cmp(&blank(&b.0))
                .then_with(|| a.0.to_string().cmp(&b.0.to_string()))
        });
        shapes.truncate(MAX_DATA_SHAPES);
        let mut homes = BTreeMap::new();
        for (shape, graphs) in &shapes {
            if let NamedOrBlankNode::NamedNode(n) = shape {
                homes.insert(n.clone(), graphs.iter().map(|g| home(g).cloned()).collect());
            }
        }
        // What they reach: blank nodes (lists among them) and the named objects of shape links,
        // of SPARQL constraints and of targets.
        let links: HashSet<NamedNode> = SHAPE_LINKS
            .iter()
            .chain(&["sparql", "target"])
            .map(|l| sh(l))
            .collect();
        let mut graph = Graph::new();
        let mut seen: HashSet<NamedOrBlankNode> = HashSet::new();
        let mut queue: VecDeque<NamedOrBlankNode> = shapes.into_iter().map(|(s, _)| s).collect();
        let mut triples = 0usize;
        while let Some(node) = queue.pop_front() {
            if !seen.insert(node.clone()) {
                continue;
            }
            self.check()?;
            for q in self.quads(Some(node.as_ref()), None, None) {
                let q = q?;
                let next = match &q.object {
                    Term::BlankNode(b) => Some(NamedOrBlankNode::from(b.clone())),
                    Term::NamedNode(n) if links.contains(&q.predicate) => {
                        Some(NamedOrBlankNode::from(n.clone()))
                    }
                    _ => None,
                };
                if graph.insert(&Triple::new(q.subject, q.predicate, q.object)) {
                    triples += 1;
                }
                if let Some(next) = next
                    && !seen.contains(&next)
                {
                    queue.push_back(next);
                }
            }
            if triples >= MAX_TRIPLES {
                break;
            }
        }
        self.prefixes(&mut graph)?;
        let profiles = self.profiles(&graph)?;
        Ok(DataShapes {
            graph,
            homes,
            profiles,
            found: total,
            cut: total > MAX_DATA_SHAPES || triples >= MAX_TRIPLES,
            generation: None,
        })
    }

    /// The profiles that the graphs read declare, and those `graph` puts a shape in.
    fn profiles(&self, graph: &Graph) -> Result<BTreeSet<NamedNode>, Error> {
        let tts = |local: &str| NamedNode::new_unchecked(format!("{}{local}", crate::shapes::TTS));
        let mut out: BTreeSet<NamedNode> = graph
            .triples_for_predicate(&tts("inProfile"))
            .filter_map(|t| match t.object {
                TermRef::NamedNode(n) => Some(n.into_owned()),
                _ => None,
            })
            .collect();
        let profile: Term = tts("Profile").into();
        for q in self.quads(None, Some(rdf::TYPE), Some(profile.as_ref())) {
            if let NamedOrBlankNode::NamedNode(n) = q?.subject {
                out.insert(n);
            }
        }
        Ok(out)
    }

    /// Adds the prefixes that the SPARQL constraints of `graph` take from other nodes (#1723):
    /// the `sh:declare`s of the objects of `sh:prefixes`, mostly an ontology, and of what those
    /// import. Nothing else of these nodes is read. Without them a constraint has no meaning,
    /// and the whole set does not compile.
    fn prefixes(&self, graph: &mut Graph) -> Result<(), Error> {
        let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
        let imports = NamedNode::new_unchecked("http://www.w3.org/2002/07/owl#imports");
        let declare = sh("declare");
        let declaration = [sh("prefix"), sh("namespace")];
        let mut queue: VecDeque<Term> = graph
            .triples_for_predicate(&sh("prefixes"))
            .map(|t| t.object.into_owned())
            .collect();
        let mut seen: HashSet<Term> = HashSet::new();
        while let Some(node) = queue.pop_front() {
            if !seen.insert(node.clone()) {
                continue;
            }
            let Some(node) = as_node(&node) else {
                continue;
            };
            self.check()?;
            for p in [&declare, &imports] {
                for q in self.quads(Some(node), Some(p.as_ref()), None) {
                    let q = q?;
                    if *p == imports {
                        queue.push_back(q.object.clone());
                    } else if let Some(declared) = as_node(&q.object) {
                        for part in &declaration {
                            for d in self.quads(Some(declared), Some(part.as_ref()), None) {
                                let d = d?;
                                graph.insert(&Triple::new(d.subject, d.predicate, d.object));
                            }
                        }
                    }
                    graph.insert(&Triple::new(q.subject, q.predicate, q.object));
                }
            }
        }
        Ok(())
    }
}

/// A term as a subject, if it can be one.
fn as_node(t: &Term) -> Option<NamedOrBlankNodeRef<'_>> {
    match t {
        Term::NamedNode(n) => Some(n.into()),
        Term::BlankNode(b) => Some(b.into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxigraph::io::RdfFormat;

    const DATA: &str = r#"@prefix ex: <http://example.com/> .
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        ex:s1 a ex:Station .
        GRAPH <urn:model> {
            ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ;
                sh:property ex:NameShape , [ sh:path ex:code ; sh:in ( "A" "B" ) ] .
            ex:NameShape sh:path ex:name ; sh:minCount 1 .
            ex:Unrelated ex:says "not read" .
        }
        GRAPH <urn:other> { ex:OtherShape sh:targetClass ex:Operator . }"#;

    fn engine() -> Engine {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::TriG, DATA.as_bytes()).unwrap();
        engine
    }

    fn iri(s: &str) -> NamedNode {
        NamedNode::new_unchecked(format!("http://example.com/{s}"))
    }

    #[test]
    fn node_shapes_and_what_they_reach_with_their_graphs() {
        let engine = engine();
        let shapes = engine.data_shapes_of(None, None).unwrap();
        assert_eq!(shapes.found, 2);
        assert!(!shapes.cut);
        let subjects: HashSet<String> =
            shapes.graph.iter().map(|t| t.subject.to_string()).collect();
        // The named property shape, the blank one and its list are read; other triples not.
        assert!(subjects.contains(&format!("<{}>", iri("NameShape").as_str())));
        assert!(shapes.graph.iter().any(|t| t.object.to_string() == "\"B\""));
        assert!(
            !shapes
                .graph
                .iter()
                .any(|t| t.object.to_string() == "\"not read\"")
        );
        assert_eq!(
            shapes.homes[&iri("StationShape")],
            BTreeSet::from([Some(NamedNode::new_unchecked("urn:model"))])
        );
    }

    /// A SPARQL constraint's prefixes come along (#1723), through imports too, and the rest of
    /// the ontology that declares them does not.
    #[test]
    fn the_prefixes_of_a_sparql_constraint_are_read_with_it() {
        let engine = Engine::new_tripletrail();
        let data = r#"@prefix ex: <http://example.com/> .
            @prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix owl: <http://www.w3.org/2002/07/owl#> .
            @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
            GRAPH <urn:model> {
                ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ;
                    sh:sparql ex:InOrder .
                ex:InOrder sh:prefixes ex:onto ;
                    sh:select "SELECT $this WHERE { $this ex:from ?a ; b:to ?b FILTER(?b <= ?a) }" .
            }
            GRAPH <urn:onto> {
                ex:onto a owl:Ontology ; ex:says "not read" ; owl:imports ex:base ;
                    sh:declare ex:declaration .
                ex:declaration sh:prefix "ex" ; sh:namespace "http://example.com/"^^xsd:anyURI ;
                    ex:says "not read" .
                ex:base owl:imports ex:onto ;
                    sh:declare [ sh:prefix "b" ; sh:namespace "http://example.com/b/"^^xsd:anyURI ] .
            }"#;
        engine.load(RdfFormat::TriG, data.as_bytes()).unwrap();
        let shapes = engine.data_shapes_of(None, None).unwrap();
        assert!(
            shapes
                .graph
                .iter()
                .any(|t| t.subject.to_string().contains("InOrder"))
        );
        crate::shacl::Shapes::compile(&shapes.graph).unwrap();
        assert!(
            !shapes
                .graph
                .iter()
                .any(|t| t.object.to_string() == "\"not read\"")
        );
        assert_eq!(shapes.homes.len(), 1);
    }

    #[test]
    fn kept_until_the_data_changes_and_read_through_the_graphs_a_caller_may_read() {
        let engine = engine();
        let first = engine.data_shapes_of(None, None).unwrap();
        let again = engine.data_shapes_of(None, None).unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert_eq!(engine.data_shapes_made(), 1);
        engine
            .update("INSERT DATA { <http://example.com/s2> a <http://example.com/Station> }")
            .unwrap();
        let after = engine.data_shapes_of(None, None).unwrap();
        assert!(!Arc::ptr_eq(&first, &after));
        assert_eq!(first.graph, after.graph);
        // A caller who may read only urn:other gets only its shape.
        let readable = ReadableGraphs {
            default_graph: true,
            named: vec![NamedNode::new_unchecked("urn:other")],
        };
        let seen = engine.data_shapes_of(Some(&readable), None).unwrap();
        assert_eq!(seen.found, 1);
        assert!(seen.homes.contains_key(&iri("OtherShape")));
        assert!(!seen.homes.contains_key(&iri("StationShape")));
    }

    /// Callers who ask for the same layer at once after a write read it once (#1533); when
    /// the one reading it stops without keeping it, the next caller reads it itself.
    #[test]
    fn callers_at_once_read_a_layer_once() {
        let engine = engine();
        let made = || engine.data_shapes_made();
        engine
            .update("INSERT DATA { <http://example.com/s2> a <http://example.com/Station> }")
            .unwrap();
        let start = std::sync::Barrier::new(4);
        let layers: Vec<Arc<DataShapes>> = std::thread::scope(|scope| {
            let callers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        engine.data_shapes_of(None, None).unwrap()
                    })
                })
                .collect();
            callers.into_iter().map(|c| c.join().unwrap()).collect()
        });
        assert_eq!(made(), 1);
        assert!(layers.iter().all(|l| Arc::ptr_eq(l, &layers[0])));
        assert!(lock(&engine.profile.data_shapes.making).is_empty());

        // A reader that stops without keeping the layer: the caller waiting for it reads it.
        engine
            .update("INSERT DATA { <http://example.com/s3> a <http://example.com/Station> }")
            .unwrap();
        let generation = match engine.store() {
            tripletrail_store::Dataset::TripleTrail(store) => store.generation(),
            tripletrail_store::Dataset::Oxigraph(_) => unreachable!(),
        };
        let cache = &engine.profile.data_shapes;
        let key = (generation, None);
        let turn = Arc::clone(lock(&cache.making).entry(key).or_default());
        let listed = Listed {
            cache,
            key,
            turn: Arc::clone(&turn),
        };
        let held = lock(&turn);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| engine.data_shapes_of(None, None).unwrap());
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert_eq!(made(), 1, "the second caller waits for the first");
            drop(held);
            drop(listed);
            assert_eq!(waiting.join().unwrap().found, layers[0].found);
        });
        assert_eq!(made(), 2);
        assert!(lock(&cache.making).is_empty());
    }
}
