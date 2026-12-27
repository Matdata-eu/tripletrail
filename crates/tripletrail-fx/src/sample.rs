//! A part of a Facade-X graph that shows its shape: whole records, from the root down.
//!
//! The first triples of a graph do not: for a table they are the links from the root to its
//! rows, so a sample of them shows the rows of a long table and no columns (#1758).

use crate::{FX, RDF};
use oxigraph::model::vocab::rdf;
use oxigraph::model::{
    GraphName, NamedNode, NamedOrBlankNode, NamedOrBlankNodeRef, Quad, Term, Triple, TripleRef,
};
use std::collections::{HashMap, HashSet};

/// How much of a graph [`FxGraph::sample`] takes.
#[derive(Clone, Copy, Debug)]
pub struct SampleSize {
    /// The items taken of one container at most, of each element name (rows of a table, items
    /// of an array, child elements). Fewer are taken, of every container alike, when those of
    /// all of them are more than `triples`.
    pub items: usize,
    /// The triples taken, about: a container's own triples are taken together.
    pub triples: usize,
}

/// The graph that `SERVICE <iri> { ?s ?p ?o }` matches, from [`crate::FxService::graph`].
pub struct FxGraph {
    quads: Vec<Quad>,
    /// The roots with the named graph of each, when there are several.
    roots: Vec<(NamedOrBlankNode, String)>,
}

impl FxGraph {
    pub(crate) fn new(quads: Vec<Quad>) -> Self {
        Self {
            quads,
            roots: Vec::new(),
        }
    }

    pub(crate) fn into_quads(self) -> Vec<Quad> {
        self.quads
    }

    /// Whether the source has several roots, as a workbook has one per sheet.
    pub(crate) fn has_roots(quads: &[Quad]) -> bool {
        quads.iter().filter(|q| is_root(q)).nth(1).is_some()
    }

    /// Of quads in the default graph and in the named graph of their root.
    pub(crate) fn with_roots(mut quads: Vec<Quad>) -> Self {
        let roots = quads
            .iter()
            .filter(|q| is_root(q))
            .filter_map(|q| match &q.graph_name {
                GraphName::NamedNode(g) => Some((q.subject.clone(), g.as_str().to_owned())),
                _ => None,
            })
            .collect();
        quads.retain(|q| q.graph_name.is_default_graph());
        Self { quads, roots }
    }

    /// The root containers with the named graph of each, when there are several: the sheets
    /// of a workbook.
    pub fn roots(&self) -> &[(NamedOrBlankNode, String)] {
        &self.roots
    }

    /// Its triples, in the order the source gives them.
    pub fn triples(&self) -> impl Iterator<Item = TripleRef<'_>> {
        self.quads
            .iter()
            .filter(|q| q.graph_name.is_default_graph())
            .map(|q| TripleRef::new(&q.subject, &q.predicate, &q.object))
    }

    /// Samples of it, one of each size: whole records, from the root down.
    pub fn sample(&self, sizes: &[SampleSize]) -> Vec<Sample> {
        let mut sampler = Sampler::new(&self.quads);
        sizes.iter().map(|&size| sampler.take(size)).collect()
    }
}

/// Whether a quad says that its subject is the root of a source.
fn is_root(q: &Quad) -> bool {
    q.predicate.as_ref() == rdf::TYPE
        && matches!(&q.object, Term::NamedNode(n) if n.as_str().strip_prefix(FX) == Some("Root"))
}

/// A sample of a graph.
pub struct Sample {
    /// Each container's own triples together, before those of the containers in it.
    pub triples: Vec<Triple>,
    /// Whether that is the whole graph, but for the coordinates of geometries that have WKT.
    pub whole: bool,
}

type Node<'a> = NamedOrBlankNodeRef<'a>;

/// A triple of a container, by its position in the graph, and how many items of the same name
/// the container has before it (0 for what is no item).
type Edge = (usize, usize);

/// Takes samples of one graph.
struct Sampler<'a> {
    quads: &'a [Quad],
    /// Each container's triples, in the default graph.
    by_subject: HashMap<Node<'a>, Vec<usize>>,
    roots: Vec<Node<'a>>,
    /// Those of the containers visited, numbered, for the next walk.
    edges: HashMap<Node<'a>, Vec<Edge>>,
}

impl<'a> Sampler<'a> {
    fn new(quads: &'a [Quad]) -> Self {
        let mut by_subject: HashMap<Node<'a>, Vec<usize>> = HashMap::new();
        let mut roots = Vec::new();
        let root = format!("{FX}Root");
        for (i, q) in quads.iter().enumerate() {
            if !q.graph_name.is_default_graph() {
                continue;
            }
            by_subject.entry(q.subject.as_ref()).or_default().push(i);
            if q.predicate.as_ref() == rdf::TYPE
                && matches!(&q.object, Term::NamedNode(n) if n.as_str() == root)
            {
                roots.push(q.subject.as_ref());
            }
        }
        Self {
            quads,
            by_subject,
            roots,
            edges: HashMap::new(),
        }
    }

    fn take(&mut self, size: SampleSize) -> Sample {
        let mut items = size.items.max(1);
        let (taken, whole) = loop {
            match self.walk(items, size.triples, items == 1) {
                Some(taken) => break taken,
                None => items /= 2,
            }
        };
        Sample {
            whole,
            triples: taken
                .into_iter()
                .map(|i| self.quads[i].clone().into())
                .collect(),
        }
    }

    /// The triples from the roots down, with at most `items` items of a name in a container.
    /// When they are more than `most`: about that many with `cut`, else `None`. And whether
    /// nothing was left out.
    ///
    /// The coordinates of a geometry that has WKT are not walked: those of one long line would
    /// take the place of the records.
    fn walk(&mut self, items: usize, most: usize, cut: bool) -> Option<(Vec<usize>, bool)> {
        let mut out = Vec::new();
        let mut whole = true;
        let mut seen: HashSet<Node<'a>> = HashSet::new();
        let mut stack: Vec<Node<'a>> = self.roots.iter().rev().copied().collect();
        while let Some(node) = stack.pop() {
            if !seen.insert(node) {
                continue;
            }
            if out.len() >= most {
                return cut.then_some((out, false));
            }
            let first = stack.len();
            let quads = self.quads;
            let edges = self.edges(node);
            let geometry = edges
                .iter()
                .any(|&(i, _)| quads[i].predicate.as_str() == crate::geo::AS_WKT);
            for &(i, before) in edges {
                if before >= items {
                    whole = false;
                    continue;
                }
                out.push(i);
                if !geometry {
                    stack.extend(container(&quads[i].object));
                }
            }
            // The first of them comes off the stack first.
            stack[first..].reverse();
        }
        Some((out, whole))
    }

    /// The triples of `node`, each once.
    fn edges(&mut self, node: Node<'a>) -> &[Edge] {
        let (quads, by_subject) = (self.quads, &self.by_subject);
        self.edges.entry(node).or_insert_with(|| {
            let own = by_subject.get(&node).map_or(&[][..], Vec::as_slice);
            let mut seen = HashSet::with_capacity(own.len());
            let mut counts: HashMap<Option<&str>, usize> = HashMap::new();
            own.iter()
                .filter(|&&i| seen.insert((&quads[i].predicate, &quads[i].object)))
                .map(|&i| {
                    let q = &quads[i];
                    if !is_slot(&q.predicate) {
                        return (i, 0);
                    }
                    let name = container(&q.object)
                        .and_then(|c| by_subject.get(&c))
                        .and_then(|own| own.iter().find_map(|&i| class(&quads[i])));
                    let count = counts.entry(name).or_default();
                    *count += 1;
                    (i, *count - 1)
                })
                .collect()
        })
    }
}

fn is_slot(p: &NamedNode) -> bool {
    p.as_str()
        .strip_prefix(RDF)
        .is_some_and(|local| local.starts_with('_'))
}

fn container(o: &Term) -> Option<Node<'_>> {
    match o {
        Term::BlankNode(b) => Some(b.as_ref().into()),
        // Containers are IRIs with `blank-nodes=false`.
        Term::NamedNode(n) => Some(n.as_ref().into()),
        Term::Literal(_) => None,
        #[allow(
            unreachable_patterns,
            reason = "triple terms are a feature of the model"
        )]
        _ => None,
    }
}

/// The class a triple gives its container: an element's name.
fn class(q: &Quad) -> Option<&str> {
    match &q.object {
        Term::NamedNode(n) if q.predicate.as_ref() == rdf::TYPE => Some(n.as_str()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FxConfig, FxService};
    use oxigraph::sparql::SparqlEvaluator;

    fn sample(name: &str, text: String, items: usize, triples: usize) -> (String, bool) {
        let fx = FxService::new(FxConfig::default(), SparqlEvaluator::new)
            .with_upload(name, text.into_bytes().into())
            .unwrap();
        let iri = format!("x-sparql-anything:location=upload:{name},csv.headers=true");
        let samples = fx
            .graph(&iri)
            .unwrap()
            .sample(&[SampleSize { items, triples }]);
        let s = &samples[0];
        let text = s.triples.iter().map(|t| format!("{t} .\n")).collect();
        (text, s.whole)
    }

    #[test]
    fn a_sample_holds_whole_records() {
        let rows: String = (0..5000).map(|i| format!("{i},n{i}\n")).collect();
        let (s, whole) = sample("t.csv", format!("id,name\n{rows}"), 100, 100_000);
        assert!(!whole);
        // The root's type, 100 links to rows, and two cells of each.
        assert_eq!(s.lines().count(), 301);
        assert!(s.contains("\"n99\"") && !s.contains("\"n100\""), "{s}");
        // Fewer rows rather than parts of rows.
        let (s, _) = sample("t.csv", format!("id,name\n{rows}"), 100, 50);
        assert_eq!(s.lines().count(), 1 + 12 * 3);
        assert!(s.contains("\"n11\""), "{s}");
        // A small file is all there.
        let (s, whole) = sample("t.csv", "id,name\n1,a\n".to_owned(), 100, 50);
        assert!(whole && s.lines().count() == 4, "{s}");
    }

    #[test]
    fn each_list_and_each_element_name_has_its_items() {
        let list = |k: &str| {
            let items: Vec<String> = (0..1000).map(|i| format!("{{\"{k}\":{i}}}")).collect();
            format!("\"{k}s\":[{}]", items.join(","))
        };
        let json = format!("{{{},{}}}", list("a"), list("b"));
        let (s, _) = sample("t.json", json, 10, 1000);
        assert_eq!(s.matches("data/a>").count(), 10, "{s}");
        assert_eq!(s.matches("data/b>").count(), 10, "{s}");
        let xml = format!(
            "<r>{}{}</r>",
            "<a n='1'/>".repeat(1000),
            "<b n='1'/>".repeat(1000)
        );
        let (s, _) = sample("t.xml", xml, 10, 1000);
        assert_eq!(s.matches("data/a>").count(), 10, "{s}");
        assert_eq!(s.matches("data/b>").count(), 10, "{s}");
    }

    /// #1761: long lines leave room for the features.
    #[test]
    fn coordinates_that_are_wkt_too_are_left_out() {
        let line: Vec<String> = (0..500).map(|i| format!("[{i},0]")).collect();
        let feature = format!(
            r#"{{"type":"Feature","properties":{{"n":1}},"geometry":{{"type":"LineString","coordinates":[{}]}}}}"#,
            line.join(",")
        );
        let json = format!(
            r#"{{"type":"FeatureCollection","features":[{}]}}"#,
            vec![feature; 100].join(",")
        );
        let fx = FxService::new(FxConfig::default(), SparqlEvaluator::new)
            .with_upload("t.geojson", json.into_bytes().into())
            .unwrap();
        let graph = fx
            .graph("x-sparql-anything:location=upload:t.geojson,geo=true")
            .unwrap();
        let s = &graph.sample(&[SampleSize {
            items: 1000,
            triples: 5000,
        }])[0];
        let count = |p: &str| {
            let with = |t: &&Triple| t.predicate.as_str().ends_with(p);
            s.triples.iter().filter(with).count()
        };
        assert!(s.whole);
        assert_eq!((count("asWKT"), count("data/n")), (100, 100));
    }

    #[test]
    fn a_document_of_many_keys_is_cut() {
        let keys: Vec<String> = (0..1000)
            .map(|i| format!("\"k{i}\":{{\"v\":{i}}}"))
            .collect();
        let (s, whole) = sample("t.json", format!("{{{}}}", keys.join(",")), 10, 1100);
        assert!(!whole);
        assert_eq!(s.lines().count(), 1100);
        assert!(s.contains("data/v>"), "{s}");
    }
}
