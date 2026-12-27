//! The Import page's drafted lift (#275): the file in its own vocabulary, mechanically. The
//! draft is made from the first records of the file's Facade-X graph:
//!
//! - one class per kind of record: the rows of a table (named after the file, or after the
//!   sheet in a workbook of several), the elements of one name in XML, in any namespace, the objects under one key in JSON or YAML, and the document itself
//!   when it has keys of its own;
//! - one property per column, key or attribute, with values typed from what they look like
//!   (`xsd:integer`, `xsd:decimal`, `xsd:double`, `xsd:boolean`, `xsd:date`,
//!   `xsd:dateTime`) when the file has only text, and as the file types them otherwise;
//! - the geometry of a feature (Shapefile, KML, GPX, GeoJSON) and of a CSV row with
//!   coordinates, as `geo:hasGeometry` and `geo:asWKT`. A GeoJSON feature's `properties` are its
//!   own, and the collection around the features is no record (#1761);
//! - links from a record to the records in it, under the key or element name that holds them;
//! - IRIs from a key column (`fx:entity`), chosen by the caller or found (unique in the whole
//!   file, on every record, named like an id), else from a row's position, else blank nodes;
//! - `prov:wasDerivedFrom` the file on every record.
//!
//! Everything is minted in the caller's source namespace. Nothing is interpreted and nothing
//! dropped but empty values: that is the uplift's work (#283). A value that does not fit its
//! column's type keeps its text, and the answer and the query say how many do (#1759). What the
//! draft cannot keep is in its [`Draft::warnings`].

use oxsdatatypes::{Boolean, Date, DateTime, Decimal, Double, Integer};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::str::FromStr;
use tripletrail::fx::{FxGraph, Sample, SampleSize};
use tripletrail::geo::cancel;
use tripletrail::oxigraph::model::{
    LiteralRef, NamedNodeRef, NamedOrBlankNode, NamedOrBlankNodeRef, TermRef, TripleRef,
};

const FX: &str = "http://sparql.xyz/facade-x/ns/";
const XYZ: &str = "http://sparql.xyz/facade-x/data/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const GEO: &str = "http://www.opengis.net/ont/geosparql#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
/// Namespaces of what a reader says about a file, where all others are of the file's own names:
/// Facade-X and RDF, GeoSPARQL's geometries, and the elements of an HTML page.
const READERS: [&str; 5] = [
    FX,
    RDF,
    "http://www.opengis.net/ont/",
    "http://www.w3.org/1999/xhtml",
    "https://html.spec.whatwg.org/",
];

/// Kinds of records a draft maps at most.
const MAX_KINDS: usize = 20;
/// Keys of one kind a draft maps at most.
const MAX_KEYS: usize = 60;

/// How the records of a kind are found in the Facade-X graph.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum How {
    /// XML elements of one name: `?n a xyz:NAME`.
    Element(String),
    /// Objects under a key (`array`: in a list under it): `?p xyz:KEY ?n`.
    Field { key: String, array: bool },
    /// The rows in the document's slots: `?root a fx:Root ; rdf:_1 ?n`; in a workbook with
    /// several sheets, those of the sheet whose graph has an IRI that ends with this: the
    /// file's name and the sheet's.
    Row(Option<String>),
    /// The document itself, when it has keys.
    Root,
}

/// A literal-valued key of a kind.
struct Column {
    /// The key's IRI in the Facade-X graph.
    iri: String,
    /// The key of the container in the record that has it (`properties` in GeoJSON), if it is
    /// not the record itself.
    under: Option<String>,
    /// The key's name (decoded), which names its property.
    name: String,
    /// The values are in a list under the key.
    array: bool,
    /// A record has more than one value.
    many: bool,
    /// The values seen, as text, when the file gives them all as plain strings.
    texts: Option<Vec<String>>,
    /// The values seen, of any type.
    values: HashSet<String>,
    /// Whether all of them are the WKT of the record's geometry.
    wkt: bool,
    /// The datatype its values are cast to.
    cast: Option<Cast>,
    /// Records that have it.
    present: usize,
}

/// A link from a record of one kind to records of another.
struct Link {
    /// The property's name.
    name: String,
    via: Via,
    target: usize,
}

#[derive(PartialEq, Eq)]
enum Via {
    /// `?n xyz:KEY ?m`, or through a list under the key; `under` as a [`Column`]'s.
    Key {
        under: Option<String>,
        iri: String,
        array: bool,
    },
    /// `?n rdf:_1 ?m` (XML child elements).
    Slot,
}

struct Kind {
    name: String,
    how: How,
    /// Records of it in the sample.
    members: usize,
    columns: Vec<Column>,
    links: Vec<Link>,
    /// Literal values in the record's slots (an XML element's text): `rdf:value`.
    text: bool,
    many_texts: bool,
    /// Records have a geometry.
    geometry: Option<Geometry>,
    /// GeoJSON features.
    features: bool,
    /// The column whose value names a record, if any.
    key: Option<usize>,
    /// Its one record is the document (the root element of XML).
    document: bool,
    /// Some of its rows have no cells, and are no records.
    blank_rows: bool,
    /// Its keys over [`MAX_KEYS`].
    more_columns: HashSet<String>,
}

impl Kind {
    /// Nothing of it is lifted.
    fn is_empty(&self) -> bool {
        self.columns.is_empty() && self.links.is_empty() && !self.text && self.geometry.is_none()
    }
}

/// Where the WKT of a record's geometry is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Geometry {
    /// `?n geo:hasGeometry [ geo:asWKT … ]`.
    Linked,
    /// `?n geo:asWKT …`: a CSV row, or a JSON object that is a GeoJSON geometry.
    Own,
}

/// A kind as the import's answer describes it, so the page can offer its key columns.
pub(crate) struct KindInfo {
    pub name: String,
    pub class: String,
    pub records: &'static str,
    pub sampled: usize,
    pub columns: Vec<String>,
    pub key: Option<String>,
    /// The columns with values that keep their text: the column, its datatype, how many.
    pub kept: Vec<(String, &'static str, usize)>,
    /// Its records have a geometry.
    pub geometry: bool,
}

impl KindInfo {
    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.name,
            "class": self.class,
            "records": self.records,
            "sampled": self.sampled,
            "columns": self.columns,
            "key": self.key,
            "geometry": self.geometry,
            "kept": self.kept.iter().map(|(column, datatype, values)| serde_json::json!({
                "column": column,
                "datatype": format!("xsd:{datatype}"),
                "values": values,
            })).collect::<Vec<_>>(),
        })
    }
}

pub(crate) struct Draft {
    pub query: String,
    pub kinds: Vec<KindInfo>,
    /// What the lift does not keep, a sentence each.
    pub warnings: Vec<String>,
}

/// `https://data.example.org/src/{stem}/`, the source namespace a file gets when none is given.
pub(crate) fn default_namespace(file: &str) -> String {
    format!("https://data.example.org/src/{}/", path_part(stem(file)))
}

/// The file's name without its extension.
pub(crate) fn stem(file: &str) -> &str {
    match file.rfind('.') {
        Some(i) if i > 0 => &file[..i],
        _ => file,
    }
}

/// What a file is drafted as, and how.
pub(crate) struct Source<'a> {
    pub file: &'a str,
    /// The SERVICE IRI it is read through.
    pub service: &'a str,
    /// Of the IRIs in the draft.
    pub namespace: &'a str,
    /// The key column of kinds by their name (`None`: no key column, absent: found).
    pub keys: &'a HashMap<String, Option<String>>,
    /// Numbers may have a decimal comma (#2100).
    pub comma: bool,
}

/// Drafts a file from its graph, given in one part or several ([`Drafting::read`]): the kinds of
/// records come from a sample of the first, the types of their values and their keys from all.
pub(crate) struct Drafting<'a> {
    source: Source<'a>,
    parts: usize,
    /// The samples of the first part: what the kinds are found in, and what the page shows.
    samples: Vec<Sample>,
    kinds: Vec<Kind>,
    warnings: Vec<String>,
    /// Those about arrays, which come after those about types and keys.
    arrays: Vec<String>,
    typed: Wanted,
    tallies: HashMap<(usize, usize), (Tally, Commas)>,
    /// The columns of each kind that may be its key, the best first.
    candidates: Vec<Vec<usize>>,
    named: Wanted,
    values: HashMap<(usize, usize), KeyValues>,
    /// The records of each kind in the file.
    records: Vec<usize>,
}

/// The values of a column that may be a key.
#[derive(Default)]
struct KeyValues {
    /// How often each comes.
    seen: HashMap<Box<str>, usize>,
    /// One came twice, and nobody chose the column: it is no key.
    no_key: bool,
}

impl<'a> Drafting<'a> {
    pub(crate) fn new(source: Source<'a>) -> Self {
        Self {
            source,
            parts: 0,
            samples: Vec::new(),
            kinds: Vec::new(),
            warnings: Vec::new(),
            arrays: Vec::new(),
            typed: Wanted::default(),
            tallies: HashMap::new(),
            candidates: Vec::new(),
            named: Wanted::default(),
            values: HashMap::new(),
            records: Vec::new(),
        }
    }

    /// Reads the next part of the file; `sizes` are those of the samples, the first of them the
    /// one to draft from. Only the rows of a table come in several parts. A part read once the
    /// work stopped ([`cancel::stopped`]) counts for nothing: the draft is dropped then.
    pub(crate) fn read(&mut self, graph: &FxGraph, sizes: &[SampleSize]) {
        self.parts += 1;
        let nodes = Nodes::new(self.source.file, graph.triples(), graph.roots());
        if self.parts == 1 {
            self.samples = graph.sample(sizes);
            let Some(sample) = self.samples.first() else {
                return;
            };
            let file = self.source.file;
            self.kinds = kinds_of(file, sample, graph.roots(), &mut self.warnings);
            self.typed = typed_columns(&self.kinds, self.source.comma);
            // The numbers of a sheet that is read so are as those of a CSV file (#2415).
            let numbers = self
                .source
                .service
                .contains("spreadsheet.typed-numbers=true");
            self.candidates = key_candidates(&self.kinds, self.source.keys, numbers);
            let candidates = self.candidates.iter().enumerate();
            self.named = Wanted::new(
                candidates.flat_map(|(k, columns)| columns.iter().map(move |&c| (k, c))),
                &self.kinds,
            );
            self.records = vec![0; self.kinds.len()];
            lost_in_arrays(&self.kinds, graph, &nodes, &mut self.arrays);
        }
        for (n, info) in &nodes.infos {
            if let Some(how) = nodes.how(*n)
                && let Some(k) = self.kinds.iter().position(|kind| kind.how == how)
            {
                let blank = info.blank && matches!(how, How::Row(_));
                self.kinds[k].blank_rows |= blank;
                self.records[k] += usize::from(!blank);
            }
        }
        let (tallies, comma) = (&mut self.tallies, self.source.comma);
        self.typed.each(&self.kinds, graph, &nodes, |column, l| {
            // Values the file itself types are not cast.
            if is_plain(l) {
                let (tally, commas) = tallies.entry(column).or_default();
                tally.add(l.value());
                if comma {
                    commas.add(l.value());
                }
            }
        });
        let (values, kinds, keys) = (&mut self.values, &self.kinds, self.source.keys);
        self.named.each(kinds, graph, &nodes, |column, l| {
            let values = values.entry(column).or_default();
            if l.value().is_empty() || values.no_key {
                return;
            }
            if let Some(n) = values.seen.get_mut(l.value()) {
                *n += 1;
                if !keys.contains_key(&kinds[column.0].name) {
                    values.no_key = true;
                    values.seen = HashMap::new();
                }
            } else if cancel::hold(KEY_VALUE + l.value().len()) {
                values.seen.insert(l.value().into(), 1);
            }
        });
    }

    /// The draft, and the samples of the file.
    pub(crate) fn finish(mut self) -> (Draft, Vec<Sample>) {
        if self.parts > 1 {
            for sample in &mut self.samples {
                sample.whole = false;
            }
        }
        choose_types(&mut self.kinds, self.tallies, &mut self.warnings);
        choose_keys(
            &mut self.kinds,
            self.source.keys,
            &self.candidates,
            self.values,
            &self.records,
            &mut self.warnings,
        );
        self.warnings.append(&mut self.arrays);
        let whole = self.samples.first().is_some_and(|s| s.whole);
        let draft = written(&self.source, self.kinds, self.warnings, whole);
        (draft, self.samples)
    }
}

/// The memory of a value of a key column, besides its text.
const KEY_VALUE: usize = 48;

/// The draft of `kinds`; `whole`: they were found in all of the file.
fn written(source: &Source<'_>, kinds: Vec<Kind>, mut warnings: Vec<String>, whole: bool) -> Draft {
    let (file, service) = (source.file, source.service);
    let mut namespace = source.namespace.to_owned();
    if !namespace.ends_with(['/', '#']) {
        namespace.push('/');
    }
    if kinds.iter().all(Kind::is_empty) {
        warnings.push(format!(
            "No records were found in {}: the draft adds nothing. Write the query yourself, from the file's triples",
            comment(file)
        ));
    }
    let query = write_query(file, service, &namespace, &kinds, whole);
    let kinds = kinds
        .iter()
        .map(|k| KindInfo {
            name: k.name.clone(),
            class: local_iri(&namespace, &pascal(&k.name)),
            records: match k.how {
                _ if k.document => "document",
                _ if k.features => "features",
                How::Element(_) => "elements",
                How::Field { .. } => "objects",
                How::Row(_) => "rows",
                How::Root => "document",
            },
            sampled: k.members,
            columns: k
                .columns
                .iter()
                .filter(|c| !c.many)
                .map(|c| c.name.clone())
                .collect(),
            key: k.key.map(|i| k.columns[i].name.clone()),
            kept: k
                .columns
                .iter()
                .filter_map(|c| {
                    let cast = c.cast.as_ref().filter(|cast| cast.kept > 0)?;
                    Some((c.name.clone(), cast.datatype, cast.kept))
                })
                .collect(),
            geometry: k.geometry.is_some(),
        })
        .collect();
    Draft {
        query,
        kinds,
        warnings,
    }
}

type Node<'a> = NamedOrBlankNodeRef<'a>;

fn is_slot(p: NamedNodeRef<'_>) -> bool {
    p.as_str()
        .strip_prefix(RDF)
        .is_some_and(|r| r.starts_with('_'))
}

/// The IRI of a key, an attribute or an element of the file; `None` for the reader's own.
fn file_name(p: NamedNodeRef<'_>) -> Option<&str> {
    (!READERS.iter().any(|r| p.as_str().starts_with(r))).then_some(p.as_str())
}

fn node(t: TermRef<'_>) -> Option<Node<'_>> {
    match t {
        TermRef::NamedNode(n) => Some(n.into()),
        TermRef::BlankNode(b) => Some(b.into()),
        #[allow(
            unreachable_patterns,
            reason = "triple terms are a feature of the model"
        )]
        _ => None,
    }
}

/// The name in the IRI of a key, without its namespace.
fn decoded(iri: &str) -> String {
    let local = iri.strip_prefix(XYZ).unwrap_or_else(|| {
        let local = iri.trim_end_matches(['/', '#']);
        local.rsplit(['/', '#']).next().unwrap_or(local)
    });
    crate::ogc::percent_decode(local).unwrap_or_else(|| local.to_owned())
}

/// What a container is known by among the records.
#[derive(Default)]
struct Info<'a> {
    /// The element's name (`xyz:NAME`, its class).
    element: Option<&'a str>,
    keys: bool,
    /// It has triples, and all of them are slots.
    slots_only: bool,
    /// It has no triples: a blank row between others.
    blank: bool,
    /// The first triple that leads to it.
    parent: Option<(Node<'a>, NamedNodeRef<'a>)>,
}

/// The containers of a graph.
struct Nodes<'a> {
    root: Option<Node<'a>>,
    /// The roots of a workbook's sheets, when it has several, with the end of the IRI of the
    /// sheet's graph, from the file's name on.
    sheets: HashMap<Node<'a>, &'a str>,
    infos: HashMap<Node<'a>, Info<'a>>,
}

impl<'a> Nodes<'a> {
    /// Of the file `file`, whose sheets have the roots `roots`.
    fn new(
        file: &str,
        triples: impl Iterator<Item = TripleRef<'a>>,
        roots: &'a [(NamedOrBlankNode, String)],
    ) -> Self {
        let mut root = None;
        let mut infos: HashMap<Node<'a>, Info<'a>> = HashMap::new();
        let (rdf_type, root_class) = (format!("{RDF}type"), format!("{FX}Root"));
        // Whether a container has triples other than slots.
        let mut others: HashSet<Node<'a>> = HashSet::new();
        for t in triples {
            let info = infos.entry(t.subject).or_default();
            if is_slot(t.predicate) {
                info.slots_only = true;
            } else {
                others.insert(t.subject);
                info.keys |= file_name(t.predicate).is_some();
                if let TermRef::NamedNode(class) = t.object
                    && t.predicate.as_str() == rdf_type
                {
                    if class.as_str() == root_class {
                        root = root.or(Some(t.subject));
                    } else if file_name(class).is_some() {
                        info.element = info.element.or(Some(class.as_str()));
                    }
                    continue;
                }
            }
            if let Some(object) = node(t.object) {
                let info = infos.entry(object).or_default();
                info.parent = info.parent.or(Some((t.subject, t.predicate)));
            }
        }
        for (n, info) in &mut infos {
            info.blank = !info.slots_only && !others.contains(n);
        }
        for n in others {
            if let Some(info) = infos.get_mut(&n) {
                info.slots_only = false;
            }
        }
        let sheets = roots
            .iter()
            .map(|(n, graph)| (n.as_ref(), &graph[graph.rfind(file).unwrap_or(0)..]))
            .collect();
        Self {
            root,
            sheets,
            infos,
        }
    }

    fn is_root(&self, n: Node<'a>) -> bool {
        Some(n) == self.root || self.sheets.contains_key(&n)
    }

    /// A list: no type, no keys, only slots (a JSON array). Not a record.
    fn is_list(&self, n: Node<'a>) -> bool {
        !self.is_root(n) && self.infos.get(&n).is_some_and(|i| i.slots_only)
    }

    /// How a record is found; `None` for what is no record.
    fn how(&self, n: Node<'a>) -> Option<How> {
        let info = self.infos.get(&n)?;
        if let Some(t) = info.element {
            return Some(How::Element(t.to_owned()));
        }
        if self.is_root(n) {
            return info.keys.then_some(How::Root);
        }
        if self.is_list(n) {
            return None;
        }
        let (parent, p) = info.parent?;
        if let Some(key) = file_name(p) {
            return Some(How::Field {
                key: key.to_owned(),
                array: false,
            });
        }
        if is_slot(p) {
            if self.is_root(parent) {
                let sheet = self.sheets.get(&parent);
                return Some(How::Row(sheet.map(|s| (*s).to_owned())));
            }
            if self.is_list(parent) {
                let (_, p) = self.infos.get(&parent)?.parent?;
                return file_name(p).map(|key| How::Field {
                    key: key.to_owned(),
                    array: true,
                });
            }
        }
        None
    }
}

/// The triples of each container of the sample: predicates and objects.
type Edges<'a> = HashMap<Node<'a>, Vec<(NamedNodeRef<'a>, TermRef<'a>)>>;

fn own_edges<'m, 'a>(edges: &'m Edges<'a>, n: Node<'a>) -> &'m [(NamedNodeRef<'a>, TermRef<'a>)] {
    edges.get(&n).map_or(&[], Vec::as_slice)
}

/// Finds the kinds of records in the sample, the document's first; `roots` are the sheets of a
/// workbook.
fn kinds_of(
    file: &str,
    sample: &Sample,
    roots: &[(NamedOrBlankNode, String)],
    warnings: &mut Vec<String>,
) -> Vec<Kind> {
    let mut out_edges: Edges<'_> = HashMap::new();
    let mut order: Vec<Node<'_>> = Vec::new();
    for t in &sample.triples {
        let t = t.as_ref();
        let e = out_edges.entry(t.subject).or_default();
        if e.is_empty() {
            order.push(t.subject);
        }
        e.push((t.predicate, t.object));
    }
    let nodes = Nodes::new(file, sample.triples.iter().map(|t| t.as_ref()), roots);
    let geojson = GeoJson::find(&out_edges, &nodes);
    let mut kinds: Vec<Kind> = Vec::new();
    let mut members: Vec<Vec<Node<'_>>> = Vec::new();
    let mut kind_of: HashMap<Node<'_>, usize> = HashMap::new();
    let mut by_how: HashMap<How, usize> = HashMap::new();
    // What is over the limits.
    let mut more_kinds: HashSet<How> = HashSet::new();
    for n in order.iter().copied() {
        if geojson.hidden.contains(&n) {
            continue;
        }
        let Some(how) = nodes.how(n) else { continue };
        let index = match by_how.get(&how) {
            Some(&i) => i,
            None => {
                if kinds.len() >= MAX_KINDS {
                    more_kinds.insert(how);
                    continue;
                }
                let base = match &how {
                    // The features are what the file is about.
                    _ if geojson.features.contains_key(&n) => stem(file).to_owned(),
                    _ if geojson.collections.contains(&n) => "collection".to_owned(),
                    How::Element(t) => decoded(t),
                    How::Field { key, .. } => decoded(key),
                    How::Row(Some(sheet)) => {
                        let name = sheet.strip_prefix(file).unwrap_or(sheet);
                        crate::ogc::percent_decode(name).unwrap_or_else(|| name.to_owned())
                    }
                    How::Row(None) | How::Root => stem(file).to_owned(),
                };
                let mut name = if base.trim().is_empty() {
                    "record".to_owned()
                } else {
                    base
                };
                while kinds.iter().any(|k| k.name == name) {
                    name.push('_');
                }
                kinds.push(Kind {
                    name,
                    how: how.clone(),
                    members: 0,
                    columns: Vec::new(),
                    links: Vec::new(),
                    text: false,
                    many_texts: false,
                    geometry: None,
                    features: false,
                    key: None,
                    document: false,
                    blank_rows: false,
                    more_columns: HashSet::new(),
                });
                members.push(Vec::new());
                by_how.insert(how, kinds.len() - 1);
                kinds.len() - 1
            }
        };
        members[index].push(n);
        kinds[index].members += 1;
        kinds[index].features |= geojson.features.contains_key(&n);
        kinds[index].document = kinds[index].members == 1 && Some(n) == nodes.root;
        kind_of.insert(n, index);
    }
    // Columns, links and text, from each record's edges.
    for (k, members) in members.iter().enumerate() {
        for n in members {
            let mut counts: HashMap<(Option<String>, String), usize> = HashMap::new();
            let mut texts = 0;
            let edges = |n| own_edges(&out_edges, n);
            let wkt = edges(*n)
                .iter()
                .find_map(|(p, o)| match o {
                    TermRef::Literal(l) if p.as_str().strip_prefix(GEO) == Some("asWKT") => {
                        Some(l.value())
                    }
                    _ => None,
                })
                .unwrap_or_default();
            // A feature's own members, without those that say it is one, and its properties.
            let feature = geojson.features.get(n);
            let own = edges(*n)
                .iter()
                .filter(|(p, _)| {
                    let key = p.as_str().strip_prefix(XYZ);
                    feature.is_none() || !matches!(key, Some("type" | "bbox"))
                })
                .map(|&(p, o)| (None, p, o));
            let properties = format!("{XYZ}properties");
            let properties = feature
                .and_then(|p| *p)
                .map(edges)
                .unwrap_or_default()
                .iter()
                .map(|&(p, o)| (Some(properties.clone()), p, o));
            for (under, p, o) in own.chain(properties) {
                if let Some(key) = file_name(p) {
                    match o {
                        TermRef::Literal(l) => {
                            add_value(&mut kinds[k], &under, key, false, l, wkt);
                            *counts.entry((under, key.to_owned())).or_default() += 1;
                        }
                        _ if node(o).is_some_and(|o| nodes.is_list(o)) => {
                            for &(_, item) in node(o)
                                .and_then(|o| out_edges.get(&o))
                                .map(Vec::as_slice)
                                .unwrap_or_default()
                            {
                                match item {
                                    TermRef::Literal(l) => {
                                        add_value(&mut kinds[k], &under, key, true, l, wkt);
                                    }
                                    _ => {
                                        if let Some(&t) = node(item).and_then(|i| kind_of.get(&i)) {
                                            add_link(
                                                &mut kinds[k],
                                                decoded(key),
                                                Via::Key {
                                                    under: under.clone(),
                                                    iri: key.to_owned(),
                                                    array: true,
                                                },
                                                t,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        _ => {
                            if let Some(&t) = node(o).and_then(|o| kind_of.get(&o)) {
                                add_link(
                                    &mut kinds[k],
                                    decoded(key),
                                    Via::Key {
                                        under,
                                        iri: key.to_owned(),
                                        array: false,
                                    },
                                    t,
                                );
                            }
                        }
                    }
                } else if p.as_str().strip_prefix(GEO) == Some("hasGeometry") {
                    kinds[k].geometry = Some(Geometry::Linked);
                } else if p.as_str().strip_prefix(GEO) == Some("asWKT") {
                    kinds[k].geometry.get_or_insert(Geometry::Own);
                } else if is_slot(p) {
                    match o {
                        TermRef::Literal(_) => texts += 1,
                        _ => {
                            if let Some(&t) = node(o).and_then(|o| kind_of.get(&o)) {
                                let name = kinds[t].name.clone();
                                add_link(&mut kinds[k], name, Via::Slot, t);
                            }
                        }
                    }
                }
            }
            for ((under, key), c) in counts {
                if let Some(col) = kinds[k]
                    .columns
                    .iter_mut()
                    .find(|c| c.iri == key && c.under == under && !c.array)
                {
                    col.present += 1;
                    col.many |= c > 1;
                }
            }
            if texts > 0 {
                kinds[k].text = true;
                kinds[k].many_texts |= texts > 1;
            }
        }
    }
    for kind in &mut kinds {
        // A column that is the geometry already.
        kind.columns.retain(|c| !c.wkt);
        // A feature's own `id`, next to one of its properties of that name.
        let names: HashSet<String> = kind
            .columns
            .iter()
            .filter(|c| c.under.is_some())
            .map(|c| c.name.clone())
            .collect();
        for column in kind.columns.iter_mut().filter(|c| c.under.is_none()) {
            if names.contains(&column.name) {
                column.name.insert_str(0, "feature_");
            }
        }
        // Keys of one name in two namespaces.
        let mut names: HashMap<String, String> = HashMap::new();
        for column in &mut kind.columns {
            while names
                .get(&column.name)
                .is_some_and(|iri| *iri != column.iri)
            {
                column.name.push('_');
            }
            names.insert(column.name.clone(), column.iri.clone());
        }
        if !kind.more_columns.is_empty() {
            warnings.push(format!(
                "{}: the draft has its first {MAX_KEYS} columns, and leaves out {} more",
                comment(&kind.name),
                kind.more_columns.len()
            ));
        }
    }
    if !more_kinds.is_empty() {
        warnings.push(format!(
            "The draft has the first {MAX_KINDS} kinds of records, and leaves out {} more",
            more_kinds.len()
        ));
    }
    kinds
}

/// The features of a GeoJSON file read with `geo=true`, whose shape is no shape of the data: a
/// feature's values are in a container of their own, and so are its coordinates.
#[derive(Default)]
struct GeoJson<'a> {
    /// The features, with the container of their properties.
    features: HashMap<Node<'a>, Option<Node<'a>>>,
    /// The collections with members of their own, which are records then.
    collections: HashSet<Node<'a>>,
    /// The containers that are no records: those of properties and geometries, and the
    /// collection when it has nothing of its own.
    hidden: HashSet<Node<'a>>,
}

impl<'a> GeoJson<'a> {
    fn find(edges: &Edges<'a>, nodes: &Nodes<'a>) -> Self {
        let value = |n: &Node<'a>, key: &str| {
            let own = edges.get(n)?;
            own.iter()
                .find(|(p, _)| p.as_str().strip_prefix(XYZ) == Some(key))
                .map(|(_, o)| *o)
        };
        let is = |n: &Node<'a>, kind: &str| matches!(value(n, "type"), Some(TermRef::Literal(l)) if l.value() == kind);
        let has_wkt = |n: &Node<'a>| {
            own_edges(edges, *n)
                .iter()
                .any(|(p, _)| p.as_str().strip_prefix(GEO) == Some("asWKT"))
        };
        let mut found = Self::default();
        let mut geometries = false;
        for n in edges.keys().filter(|n| is(n, "Feature")) {
            let properties = value(n, "properties")
                .and_then(node)
                .filter(|p| !nodes.is_list(*p));
            found.hidden.extend(properties);
            if let Some(g) = value(n, "geometry").and_then(node).filter(|g| has_wkt(g)) {
                found.hidden.insert(g);
                geometries = true;
            }
            found.features.insert(*n, properties);
        }
        if !geometries {
            // Not read as GeoJSON, or no geometry in it: an object as any other.
            return Self::default();
        }
        for (n, own) in edges.iter().filter(|(n, _)| is(n, "FeatureCollection")) {
            // The coordinate system is in the WKT.
            let crs = value(n, "crs").and_then(node);
            found.hidden.extend(crs);
            found
                .hidden
                .extend(crs.and_then(|c| value(&c, "properties")).and_then(node));
            let known = ["type", "features", "crs", "bbox", "name"];
            if own.iter().all(|(p, _)| {
                p.as_str()
                    .strip_prefix(XYZ)
                    .is_none_or(|key| known.contains(&key))
            }) {
                found.hidden.insert(*n);
            } else {
                found.collections.insert(*n);
            }
        }
        found
    }
}

/// Adds the literal `l` under `key` to its column; `wkt` is the record's own, if it has any.
fn add_value(
    kind: &mut Kind,
    under: &Option<String>,
    key: &str,
    array: bool,
    l: LiteralRef<'_>,
    wkt: &str,
) {
    let plain = is_plain(l);
    let col = match kind
        .columns
        .iter()
        .position(|c| c.iri == key && c.array == array && &c.under == under)
    {
        Some(i) => &mut kind.columns[i],
        None => {
            if kind.columns.len() >= MAX_KEYS {
                kind.more_columns.insert(key.to_owned());
                return;
            }
            kind.columns.push(Column {
                iri: key.to_owned(),
                under: under.clone(),
                name: decoded(key),
                array,
                many: array,
                texts: Some(Vec::new()),
                values: HashSet::new(),
                wkt: !wkt.is_empty(),
                cast: None,
                present: 0,
            });
            let last = kind.columns.len() - 1;
            &mut kind.columns[last]
        }
    };
    // Behind the CRS the WKT may start with.
    let text = l.value().trim();
    col.wkt &= text.is_empty() || (text.ends_with(')') && wkt.ends_with(text));
    col.values.insert(l.value().to_owned());
    if !plain {
        col.texts = None;
    } else if let Some(t) = &mut col.texts {
        t.push(l.value().to_owned());
    }
}

fn add_link(kind: &mut Kind, name: String, via: Via, target: usize) {
    if !kind
        .links
        .iter()
        .any(|l| l.via == via && l.target == target)
    {
        kind.links.push(Link { name, via, target });
    }
}

/// How well a column's name says that it names the records: `id` itself first.
fn key_score(name: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "id" | "@id" => Some(0),
        "code" | "key" | "identifier" | "uri" | "iri" => Some(1),
        _ if lower.ends_with("id") || lower.ends_with("code") || lower.ends_with("key") => Some(2),
        _ => None,
    }
}

/// The columns of each kind that may be its key, the best first: the caller's choice, else those on
/// every record of the sample that are named as an id is (`id`, `code`, `key`, `…_id`, `…Code`).
/// With `numbers`, a column of numbers may be found too.
fn key_candidates(
    kinds: &[Kind],
    chosen: &HashMap<String, Option<String>>,
    numbers: bool,
) -> Vec<Vec<usize>> {
    kinds
        .iter()
        .map(|kind| {
            let single = |c: &Column| !c.many;
            match chosen.get(&kind.name) {
                Some(None) => Vec::new(),
                Some(Some(name)) => kind
                    .columns
                    .iter()
                    .position(|c| single(c) && &c.name == name)
                    .into_iter()
                    .collect(),
                None if kind.members < 2 || kind.how == How::Root => Vec::new(),
                None => {
                    let mut found: Vec<(u8, usize)> = kind
                        .columns
                        .iter()
                        .enumerate()
                        // Features often have numbers for ids, and no other name.
                        .filter(|(_, c)| {
                            single(c)
                                && c.present == kind.members
                                && (kind.features || numbers || c.texts.is_some())
                        })
                        .filter_map(|(i, c)| key_score(&c.name).map(|s| (s, i)))
                        .collect();
                    found.sort_unstable();
                    found.into_iter().map(|(_, i)| i).collect()
                }
            }
        })
        .collect()
}

/// Gives each kind its key column: the caller's choice, else the first of the `candidates` that
/// names each record: on every one of the `records` of the whole file, not only of the sample,
/// with a value of its own each (#2046).
fn choose_keys(
    kinds: &mut [Kind],
    chosen: &HashMap<String, Option<String>>,
    candidates: &[Vec<usize>],
    mut values: HashMap<(usize, usize), KeyValues>,
    records: &[usize],
    warnings: &mut Vec<String>,
) {
    for (k, columns) in candidates.iter().enumerate() {
        for &c in columns {
            let values = values.remove(&(k, c)).unwrap_or_default();
            if values.no_key {
                continue;
            }
            let shared: usize = values.seen.values().filter(|&&n| n > 1).sum();
            let without = records[k].saturating_sub(values.seen.values().sum());
            let picked = chosen.contains_key(&kinds[k].name);
            if !picked && (shared > 0 || without > 0) {
                continue;
            }
            kinds[k].key = Some(c);
            let what = |n: usize| match (&kinds[k].how, n) {
                (How::Row(_), 1) => "1 row has".to_owned(),
                (How::Row(_), n) => format!("{n} rows have"),
                (_, 1) => "1 record has".to_owned(),
                (_, n) => format!("{n} records have"),
            };
            let of = format!(
                "{}: {}",
                comment(&kinds[k].name),
                comment(&kinds[k].columns[c].name)
            );
            if shared > 0 {
                warnings.push(format!(
                    "{of} is no key: {} a value that another has too, and those with the same value become one record",
                    what(shared)
                ));
            }
            if without > 0 {
                warnings.push(format!(
                    "{of} is no key: {} no value for it, and {}",
                    what(without),
                    match kinds[k].how {
                        How::Row(_) => "the IRI comes from the row number",
                        _ => "no IRI",
                    }
                ));
            }
            break;
        }
    }
}

/// Says which arrays the draft does not keep as they are (#2048): it lifts an array as the values
/// of one property, so an array in an array is left out, and one with a value twice loses the
/// repeat and the order.
fn lost_in_arrays(kinds: &[Kind], graph: &FxGraph, nodes: &Nodes<'_>, warnings: &mut Vec<String>) {
    // The key of a list, and the kind that has it, if the draft has that.
    let place = |record: Node<'_>, key: &str| -> Option<(usize, String)> {
        let how = nodes.how(record)?;
        let k = kinds.iter().position(|kind| {
            kind.how == how
                || (kind.features
                    && matches!(&how, How::Field { key, array: false } if key.strip_prefix(XYZ) == Some("properties")))
        })?;
        // The geometry has them.
        let wkt = kinds[k].geometry == Some(Geometry::Own)
            && key.strip_prefix(XYZ) == Some("coordinates");
        (!wkt).then(|| (k, decoded(key)))
    };
    let mut nested: BTreeSet<(usize, String)> = BTreeSet::new();
    let mut repeats: BTreeMap<(usize, String), usize> = BTreeMap::new();
    let mut lists: HashMap<Node<'_>, (HashSet<TermRef<'_>>, bool)> = HashMap::new();
    for t in graph.triples() {
        if is_slot(t.predicate)
            && nodes.is_list(t.subject)
            && matches!(t.object, TermRef::Literal(_))
        {
            let (seen, repeated) = lists.entry(t.subject).or_default();
            *repeated |= !seen.insert(t.object);
        }
    }
    for (n, info) in nodes.infos.iter().filter(|(n, _)| nodes.is_list(**n)) {
        let Some((parent, p)) = info.parent else {
            continue;
        };
        if let Some(key) = file_name(p) {
            if lists.get(n).is_some_and(|(_, repeated)| *repeated)
                && let Some(at) = place(parent, key)
            {
                *repeats.entry(at).or_default() += 1;
            }
        } else if nodes.is_list(parent) {
            // Up to the key that holds the outermost.
            let mut up = parent;
            while let Some((next, p)) = nodes.infos.get(&up).and_then(|i| i.parent) {
                if let Some(key) = file_name(p) {
                    nested.extend(place(next, key));
                    break;
                }
                if !nodes.is_list(next) {
                    break;
                }
                up = next;
            }
        }
    }
    for (k, key) in nested {
        warnings.push(format!(
            "{}: {} has arrays inside arrays, which the draft leaves out",
            comment(&kinds[k].name),
            comment(&key)
        ));
    }
    for ((k, key), n) in repeats {
        warnings.push(format!(
            "{}: {} has a value more than once in {n} {}: each value is lifted once, and the order is not kept",
            comment(&kinds[k].name),
            comment(&key),
            if n == 1 { "record" } else { "records" }
        ));
    }
}

/// Columns whose values in the whole file are looked at.
#[derive(Default)]
struct Wanted {
    /// By their key: of one value, and of a list.
    columns: [HashMap<String, Vec<(usize, usize)>>; 2],
}

impl Wanted {
    /// Of kinds and their columns, by their numbers.
    fn new(columns: impl Iterator<Item = (usize, usize)>, kinds: &[Kind]) -> Self {
        let mut wanted = Self {
            columns: Default::default(),
        };
        for (k, c) in columns {
            let column = &kinds[k].columns[c];
            wanted.columns[usize::from(column.array)]
                .entry(column.iri.clone())
                .or_default()
                .push((k, c));
        }
        wanted
    }

    /// Calls `f` with each value of the columns in the file.
    fn each<'a>(
        &self,
        kinds: &[Kind],
        graph: &'a FxGraph,
        nodes: &Nodes<'a>,
        mut f: impl FnMut((usize, usize), LiteralRef<'a>),
    ) {
        if self.columns.iter().all(HashMap::is_empty) {
            return;
        }
        // The kinds of the record looked at last: its values mostly come together.
        let mut last: Option<(Node<'_>, Option<How>)> = None;
        for t in graph.triples() {
            if cancel::stopped() {
                return;
            }
            let TermRef::Literal(l) = t.object else {
                continue;
            };
            let (record, key, array) = if let Some(key) = file_name(t.predicate) {
                (t.subject, key, false)
            } else if is_slot(t.predicate)
                && nodes.is_list(t.subject)
                && let Some((record, p)) = nodes.infos.get(&t.subject).and_then(|i| i.parent)
                && let Some(key) = file_name(p)
            {
                (record, key, true)
            } else {
                continue;
            };
            let Some(columns) = self.columns[usize::from(array)].get(key) else {
                continue;
            };
            if last.as_ref().is_none_or(|(n, _)| *n != record) {
                last = Some((record, nodes.how(record)));
            }
            let how = last.as_ref().and_then(|(_, how)| how.as_ref());
            for &(k, c) in columns {
                let of_kind = match &kinds[k].columns[c].under {
                    None => how == Some(&kinds[k].how),
                    Some(under) => {
                        matches!(how, Some(How::Field { key, array: false }) if key == under)
                    }
                };
                if of_kind {
                    f((k, c), l);
                }
            }
        }
    }
}

/// A plain string, which is all that CSV and XML have.
fn is_plain(l: LiteralRef<'_>) -> bool {
    l.language().is_none() && l.datatype().as_str().strip_prefix(XSD) == Some("string")
}

/// The datatype of a column's values.
struct Cast {
    datatype: &'static str,
    /// Values in the file that it does not take, which keep their text.
    kept: usize,
    /// They have a decimal comma, which the cast makes a point.
    comma: bool,
    /// They have points between their thousands, which the cast leaves out (#2279).
    groups: bool,
}

/// The datatypes a column can get, the first that fits first.
const TYPES: [&str; 6] = [
    "integer", "decimal", "double", "boolean", "date", "dateTime",
];

/// How many of a column's values look like each of the [`TYPES`], and how many its cast takes.
#[derive(Default)]
struct Tally {
    values: usize,
    look: [usize; TYPES.len()],
    fit: [usize; TYPES.len()],
    /// Some are codes of digits, which a number would change.
    codes: bool,
}

impl Tally {
    fn add(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        // As the draft's FILTER: only empty values are left out.
        self.values += 1;
        let trimmed = text.trim();
        // Blank ones say nothing about the type, and no type takes them.
        if trimmed.is_empty() {
            return;
        }
        self.codes |= trimmed.len() > 1
            && trimmed.starts_with('0')
            && trimmed.bytes().all(|b| b.is_ascii_digit());
        for (i, datatype) in TYPES.iter().enumerate() {
            self.look[i] += usize::from(looks_like(trimmed, datatype));
            self.fit[i] += usize::from(casts(text, datatype));
        }
    }

    /// The type that the most values look like, the first of those, when it takes most of them
    /// (#2049). The others keep their text.
    fn cast(&self) -> Option<Cast> {
        let most = *self.look.iter().max()?;
        let i = self.look.iter().position(|&n| n == most)?;
        let number = matches!(TYPES[i], "integer" | "decimal" | "double");
        (self.fit[i] * 2 > self.values && !(number && self.codes)).then(|| Cast {
            datatype: TYPES[i],
            kept: self.values - self.fit[i],
            comma: false,
            groups: false,
        })
    }
}

/// The values of a column with a point for each comma.
#[derive(Default)]
struct Commas {
    tally: Tally,
    /// The same without the points.
    grouped: Tally,
    /// The first number with a decimal comma, and the first with a point between thousands too.
    example: Option<String>,
    both: Option<String>,
    /// Some have a point: `1.234` beside `1,5` may be a thousand.
    points: bool,
    /// Some have a point that is not between thousands.
    other_points: bool,
}

impl Commas {
    fn add(&mut self, text: &str) {
        let trimmed = text.trim();
        if self.example.is_none() && crate::decimal_comma::pointed(trimmed).is_some() {
            self.example = Some(trimmed.to_owned());
        }
        let both = crate::decimal_comma::has_both(trimmed);
        if both && self.both.is_none() {
            self.both = Some(trimmed.to_owned());
        }
        let point = trimmed.contains('.') && trimmed.bytes().any(|b| b.is_ascii_digit());
        self.points |= point;
        self.other_points |= point && !both && !crate::decimal_comma::is_grouped(trimmed);
        self.tally.add(&text.replace(',', "."));
        self.grouped.add(&text.replace('.', "").replace(',', "."));
    }

    /// The type of the numbers, and one with a comma.
    fn cast(self) -> Option<(Cast, String)> {
        let groups = self.both.is_some() && !self.other_points;
        let example = self.both.or(self.example);
        let example = example.filter(|_| groups || !self.points)?;
        let cast = if groups { self.grouped } else { self.tally }.cast()?;
        matches!(cast.datatype, "decimal" | "double").then_some((
            Cast {
                comma: true,
                groups,
                ..cast
            },
            example,
        ))
    }
}

/// The columns with only text of which some values look typed. With `comma`, a decimal comma does.
fn typed_columns(kinds: &[Kind], comma: bool) -> Wanted {
    let typed = |c: &Column| {
        let mut texts = c.texts.iter().flatten();
        texts.any(|t| {
            let t = t.trim();
            TYPES.iter().any(|datatype| looks_like(t, datatype))
                || (comma && crate::decimal_comma::pointed(t).is_some())
        })
    };
    Wanted::new(
        kinds.iter().enumerate().flat_map(|(k, kind)| {
            let columns = kind.columns.iter().enumerate();
            columns.filter(|(_, c)| typed(c)).map(move |(c, _)| (k, c))
        }),
        kinds,
    )
}

/// Gives each of the columns in `tallies` the datatype that most of its values in the file look
/// like. One with decimal commas and no points but those of thousands gets the type of its numbers
/// with points in their place, and `warnings` names it.
fn choose_types(
    kinds: &mut [Kind],
    tallies: HashMap<(usize, usize), (Tally, Commas)>,
    warnings: &mut Vec<String>,
) {
    let mut read: Vec<((usize, usize), String)> = Vec::new();
    for ((k, c), (tally, commas)) in tallies {
        let cast = commas.cast().map(|(cast, example)| {
            read.push(((k, c), example));
            cast
        });
        kinds[k].columns[c].cast = cast.or_else(|| tally.cast());
    }
    read.sort();
    if let Some((_, example)) = read.first() {
        let mut names: Vec<&str> = Vec::new();
        for ((k, c), _) in &read {
            let name = kinds[*k].columns[*c].name.as_str();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        warnings.push(crate::decimal_comma::read_so(&names, example));
    }
}

fn looks_like(s: &str, datatype: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let integer = |s: &str| {
        let s = s.strip_prefix(['+', '-']).unwrap_or(s);
        // "007" is a code, not a number.
        digits(s) && (s.len() == 1 || !s.starts_with('0'))
    };
    let decimal = |s: &str| {
        let body = s.strip_prefix(['+', '-']).unwrap_or(s);
        match body.split_once('.') {
            Some((a, b)) => (a.is_empty() || integer(a) || a == "0") && digits(b),
            None => integer(s),
        }
    };
    let double = |s: &str| {
        let lower = s.to_ascii_lowercase();
        match lower.split_once('e') {
            // "1.5e-04", as C, Python and R write it (#2050).
            Some((m, e)) => decimal(m) && digits(e.strip_prefix(['+', '-']).unwrap_or(e)),
            None => decimal(s),
        }
    };
    let date = |s: &str| {
        let b = s.as_bytes();
        b.len() == 10
            && b[4] == b'-'
            && b[7] == b'-'
            && digits(&s[..4])
            && digits(&s[5..7])
            && digits(&s[8..])
    };
    match datatype {
        // A longer number is a decimal.
        "integer" => integer(s) && s.parse::<i64>().is_ok(),
        "decimal" => decimal(s),
        "double" => double(s),
        "boolean" => s == "true" || s == "false",
        "date" => date(s),
        // By bytes: a value with a character over byte 10 is no date-time, and no panic.
        "dateTime" => s.len() >= 19 && s.as_bytes()[10] == b'T' && s.get(..10).is_some_and(date),
        _ => false,
    }
}

/// Whether the query's cast of a text to the datatype gives a value.
fn casts(text: &str, datatype: &str) -> bool {
    match datatype {
        "integer" => Integer::from_str(text.trim()).is_ok(),
        "decimal" => Decimal::from_str(text).is_ok(),
        "double" => Double::from_str(text).is_ok(),
        "boolean" => Boolean::from_str(text).is_ok(),
        "date" => Date::from_str(text).is_ok(),
        "dateTime" => DateTime::from_str(text).is_ok(),
        _ => false,
    }
}

/// `StationName` for `station name`, `station_name` and `stationName`.
fn pascal(name: &str) -> String {
    let mut out = String::new();
    for part in name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| !p.is_empty())
    {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, "Record");
    }
    out
}

/// A name as a path segment of IRIs: lower case letters, digits and `-`.
fn path_part(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_owned();
    if out.is_empty() {
        "data".to_owned()
    } else {
        out
    }
}

/// `src:name` when the name is a safe local name, else the full IRI with it percent-encoded.
fn term(namespace: &str, name: &str) -> String {
    let safe = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if safe {
        format!("src:{name}")
    } else {
        format!("<{}>", local_iri(namespace, name))
    }
}

/// A name as the text of a `#` comment: on one line, so that what a file names stays a comment.
fn comment(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn local_iri(namespace: &str, name: &str) -> String {
    let mut iri = namespace.to_owned();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            iri.push(b as char);
        } else {
            let _ = write!(iri, "%{b:02X}");
        }
    }
    iri
}

/// A SPARQL variable name made of `parts`, kept apart from those already `taken`.
fn var(taken: &mut HashSet<String>, parts: &[&str]) -> String {
    let mut name: String = parts
        .join("_")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert(0, 'v');
    }
    while !taken.insert(name.clone()) {
        name.push('_');
    }
    name
}

fn sparql_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `xyz:name` for a Facade-X key whose name is a safe local name, else `<IRI>`.
fn key_term(iri: &str) -> String {
    match iri.strip_prefix(XYZ) {
        Some(local)
            if local.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && local
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') =>
        {
            format!("xyz:{local}")
        }
        _ => format!("<{iri}>"),
    }
}

/// The path from a record to a key's value, through the container it is `under`.
fn key_path(under: &Option<String>, iri: &str) -> String {
    match under {
        Some(under) => format!("{}/{}", key_term(under), key_term(iri)),
        None => key_term(iri),
    }
}

const SLOT_FILTER: &str = "STRSTARTS(STR(?{s}), STR(rdf:_))";

/// The patterns that find a record of `kind` as `?{node}` (with `?{slot}` free for its slot).
fn find(kind: &Kind, node: &str, aux: &str, out: &mut String) {
    let slot_filter = |s: &str| SLOT_FILTER.replace("{s}", s);
    match &kind.how {
        How::Element(t) => {
            let _ = writeln!(out, "      ?{node} a {} .", key_term(t));
        }
        How::Field { key, array: false } => {
            let _ = writeln!(out, "      ?{aux}_parent {k} ?{node} .", k = key_term(key));
            let _ = writeln!(out, "      FILTER(isBlank(?{node}))");
        }
        How::Field { key, array: true } => {
            let _ = writeln!(
                out,
                "      ?{aux}_parent {k} ?{aux}_list . ?{aux}_list ?{aux}_slot ?{node} .",
                k = key_term(key)
            );
            let _ = writeln!(
                out,
                "      FILTER(isBlank(?{node}) && {})",
                slot_filter(&format!("{aux}_slot"))
            );
        }
        How::Row(_) => {
            let _ = writeln!(out, "      ?{aux}_root a fx:Root ; ?{aux}_slot ?{node} .");
            let _ = writeln!(
                out,
                "      FILTER(isBlank(?{node}) && {})",
                slot_filter(&format!("{aux}_slot"))
            );
            if kind.blank_rows {
                let _ = writeln!(
                    out,
                    "      FILTER EXISTS {{ ?{node} ?{aux}_any ?{aux}_cell }}"
                );
            }
        }
        How::Root => {
            let _ = writeln!(out, "      ?{node} a fx:Root .");
        }
    }
}

/// The BIND that names a record `?{node}` of `kind` as `?{subject}`.
fn name(kind: &Kind, node: &str, aux: &str, subject: &str, out: &mut String) {
    let path = sparql_string(&format!("{}/", path_part(&kind.name)));
    match (kind.key, &kind.how) {
        (Some(i), _) => {
            // A row without a key gets its number, apart from the keys.
            let row = match &kind.how {
                How::Row(_) => format!(
                    "fx:entity(STR(src:), {path}, \"row/\", STRAFTER(STR(?{aux}_slot), STR(rdf:_))), "
                ),
                _ => String::new(),
            };
            let _ = writeln!(
                out,
                "      OPTIONAL {{ ?{node} {} ?{aux}_key FILTER(STR(?{aux}_key) != \"\") }}",
                key_path(&kind.columns[i].under, &kind.columns[i].iri)
            );
            let _ = writeln!(
                out,
                "      BIND(COALESCE(fx:entity(STR(src:), {path}, ?{aux}_key), {row}?{node}) AS ?{subject})"
            );
        }
        // A feature's place in the file.
        (None, How::Row(_)) | (None, How::Field { array: true, .. })
            if kind.features || matches!(kind.how, How::Row(_)) =>
        {
            let _ = writeln!(
                out,
                "      BIND(fx:entity(STR(src:), {path}, STRAFTER(STR(?{aux}_slot), STR(rdf:_))) AS ?{subject})"
            );
        }
        (None, How::Root) | (None, How::Element(_)) if kind.document || kind.how == How::Root => {
            let _ = writeln!(
                out,
                "      BIND(IRI(CONCAT(STR(src:), {})) AS ?{subject})",
                sparql_string(&path_part(&kind.name))
            );
        }
        (None, _) => {
            let _ = writeln!(out, "      BIND(?{node} AS ?{subject})");
        }
    }
}

/// The value of a column, typed, as `?{value}` from `?{node}`.
fn value(column: &Column, node: &str, raw: &str, value: &str, out: &mut String) {
    let reach = if column.array {
        format!(
            "?{node} {} ?{raw}_list . ?{raw}_list ?{raw}_slot ?{raw} . FILTER(isLiteral(?{raw}))",
            key_path(&column.under, &column.iri)
        )
    } else {
        format!("?{node} {} ?{raw} .", key_path(&column.under, &column.iri))
    };
    match &column.cast {
        Some(Cast {
            datatype: t,
            comma,
            groups,
            ..
        }) => {
            let text = if *groups {
                format!("REPLACE(REPLACE(STR(?{raw}), \"[.]\", \"\"), \",\", \".\")")
            } else if *comma {
                format!("REPLACE(STR(?{raw}), \",\", \".\")")
            } else {
                format!("STR(?{raw})")
            };
            let _ = write!(
                out,
                "{reach} FILTER(STR(?{raw}) != \"\") BIND(COALESCE(xsd:{t}({text}), ?{raw}) AS ?{value})"
            );
        }
        None if column.texts.is_some() => {
            let _ = write!(
                out,
                "{reach} FILTER(STR(?{raw}) != \"\") BIND(?{raw} AS ?{value})"
            );
        }
        None => {
            // An empty cell in a column of numbers.
            let empty = column.values.contains("");
            let filter = if empty {
                format!(" FILTER(STR(?{raw}) != \"\")")
            } else {
                String::new()
            };
            let _ = write!(out, "{reach}{filter} BIND(?{raw} AS ?{value})");
        }
    }
}

/// `whole`: the kinds come from the whole file, not from its first records.
fn write_query(file: &str, service: &str, namespace: &str, kinds: &[Kind], whole: bool) -> String {
    let mut taken: HashSet<String> = HashSet::new();
    let source = local_iri(namespace, file);
    let mut template = String::new();
    let mut branches: Vec<String> = Vec::new();
    let subjects: Vec<String> = kinds
        .iter()
        .map(|k| var(&mut taken, &[&path_part(&k.name).replace('-', "_")]))
        .collect();
    for (k, kind) in kinds.iter().enumerate() {
        if kind.is_empty() {
            continue;
        }
        let subject = &subjects[k];
        let node = var(&mut taken, &["_", subject]);
        let aux = node.clone();
        let _ = write!(
            template,
            "  ?{subject} a {} ;\n    prov:wasDerivedFrom <{source}>",
            term(namespace, &pascal(&kind.name))
        );
        let first = branches.len();
        // The main branch: the record and its single values.
        let mut main = String::new();
        let _ = writeln!(
            main,
            "      # {} ({})",
            comment(&kind.name),
            match kind.how {
                _ if kind.features => "features",
                How::Element(_) => "elements",
                How::Field { .. } => "objects under a key",
                How::Row(_) => "rows",
                How::Root => "the document",
            }
        );
        find(kind, &node, &aux, &mut main);
        name(kind, &node, &aux, subject, &mut main);
        let mut extra: Vec<String> = Vec::new();
        for column in &kind.columns {
            let v = var(&mut taken, &[subject, &column.name]);
            let _ = write!(template, " ;\n    {} ?{v}", term(namespace, &column.name));
            if let Some(Cast { datatype, kept, .. }) = column.cast
                && kept > 0
            {
                let _ = writeln!(
                    main,
                    "      # {}: {kept} {} no xsd:{datatype} and {} text",
                    comment(&column.name),
                    if kept == 1 { "value is" } else { "values are" },
                    if kept == 1 { "stays" } else { "stay" },
                );
            }
            let raw = var(&mut taken, &["_", &v]);
            let mut pattern = String::new();
            value(column, &node, &raw, &v, &mut pattern);
            if column.many {
                let mut branch = String::new();
                find(kind, &node, &aux, &mut branch);
                name(kind, &node, &aux, subject, &mut branch);
                let _ = writeln!(branch, "      {pattern}");
                extra.push(branch);
            } else {
                let _ = writeln!(main, "      OPTIONAL {{ {pattern} }}");
            }
        }
        if kind.text {
            let v = var(&mut taken, &[subject, "text"]);
            let _ = write!(template, " ;\n    rdf:value ?{v}");
            let raw = var(&mut taken, &["_", &v]);
            let pattern = format!(
                "?{node} ?{raw}_slot ?{raw} . FILTER(isLiteral(?{raw}) && STR(?{raw}) != \"\" && {}) BIND(?{raw} AS ?{v})",
                SLOT_FILTER.replace("{s}", &format!("{raw}_slot"))
            );
            if kind.many_texts {
                let mut branch = String::new();
                find(kind, &node, &aux, &mut branch);
                name(kind, &node, &aux, subject, &mut branch);
                let _ = writeln!(branch, "      {pattern}");
                extra.push(branch);
            } else {
                let _ = writeln!(main, "      OPTIONAL {{ {pattern} }}");
            }
        }
        for link in &kind.links {
            let target = &kinds[link.target];
            let v = var(&mut taken, &[subject, &link.name]);
            let _ = write!(template, " ;\n    {} ?{v}", term(namespace, &link.name));
            let m = var(&mut taken, &["_", &v]);
            let mut branch = String::new();
            find(kind, &node, &aux, &mut branch);
            name(kind, &node, &aux, subject, &mut branch);
            match &link.via {
                Via::Key {
                    under,
                    iri,
                    array: false,
                } => {
                    let _ = writeln!(branch, "      ?{node} {k} ?{m} .", k = key_path(under, iri));
                }
                Via::Key {
                    under,
                    iri,
                    array: true,
                } => {
                    let _ = writeln!(
                        branch,
                        "      ?{node} {k} ?{m}_list . ?{m}_list ?{m}_slot ?{m} . FILTER({})",
                        SLOT_FILTER.replace("{s}", &format!("{m}_slot")),
                        k = key_path(under, iri),
                    );
                }
                Via::Slot => {
                    let _ = writeln!(
                        branch,
                        "      ?{node} ?{m}_slot ?{m} . FILTER({})",
                        SLOT_FILTER.replace("{s}", &format!("{m}_slot"))
                    );
                    if let How::Element(t) = &target.how {
                        let _ = writeln!(branch, "      ?{m} a {} .", key_term(t));
                    }
                }
            }
            let _ = writeln!(branch, "      FILTER(isBlank(?{m}))");
            name(target, &m, &m, &v, &mut branch);
            extra.push(branch);
        }
        if let Some(geometry) = kind.geometry {
            let g = var(&mut taken, &[subject, "geometry"]);
            let wkt = var(&mut taken, &[subject, "wkt"]);
            let raw = var(&mut taken, &["_", &g]);
            let _ = write!(
                template,
                " ;\n    geo:hasGeometry ?{g} .\n  ?{g} geo:asWKT ?{wkt}"
            );
            let _ = match geometry {
                Geometry::Linked => writeln!(
                    main,
                    "      OPTIONAL {{ ?{node} geo:hasGeometry ?{raw} . ?{raw} geo:asWKT ?{wkt} }}"
                ),
                Geometry::Own => writeln!(
                    main,
                    "      OPTIONAL {{ ?{node} geo:asWKT ?{wkt} BIND(BNODE() AS ?{raw}) }}"
                ),
            };
            let _ = writeln!(
                main,
                "      BIND(IF(BOUND(?{raw}) && isIRI(?{subject}), IRI(CONCAT(STR(?{subject}), \"/geometry\")), ?{raw}) AS ?{g})"
            );
        }
        template.push_str(" .\n");
        branches.push(main);
        branches.extend(extra);
        if let How::Row(Some(sheet)) = &kind.how {
            // The rows of this sheet only: each sheet is a graph, `<file><sheet>`.
            for branch in &mut branches[first..] {
                *branch = format!(
                    "      GRAPH ?{aux}_sheet {{\n{branch}      }}\n      FILTER(STRENDS(STR(?{aux}_sheet), {}))\n",
                    sparql_string(sheet)
                );
            }
        }
    }
    let mut q = String::new();
    let _ = write!(
        q,
        "PREFIX fx: <{FX}>\n\
         PREFIX xyz: <{XYZ}>\n\
         PREFIX rdf: <{RDF}>\n\
         PREFIX xsd: <{XSD}>\n\
         PREFIX prov: <http://www.w3.org/ns/prov#>\n{}\
         PREFIX src: <{namespace}>\n\n\
         # {} in its own vocabulary: a class per kind of record, a property per key.\n{}\
         CONSTRUCT {{\n{template}}} WHERE {{\n  SERVICE <{service}> {{\n",
        if kinds.iter().any(|k| k.geometry.is_some()) {
            format!("PREFIX geo: <{GEO}>\n")
        } else {
            String::new()
        },
        comment(file),
        if whole {
            ""
        } else {
            "# Drafted from the first records: a key that only later ones have is not in it.\n"
        }
    );
    if branches.is_empty() {
        q.push_str("    ?s ?p ?o FILTER(false)\n");
    }
    for (i, b) in branches.iter().enumerate() {
        q.push_str(if i == 0 { "    {\n" } else { "    UNION {\n" });
        q.push_str(b);
        q.push_str("    }\n");
    }
    q.push_str("  }\n}\n");
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_typed_from_what_they_look_like() {
        let t = |v: &[&str]| {
            let mut tally = Tally::default();
            v.iter().for_each(|v| tally.add(v));
            tally.cast().map(|c| c.datatype)
        };
        assert_eq!(t(&["1", "-20", ""]), Some("integer"));
        assert_eq!(t(&["1", "2.5", ".5"]), Some("decimal"));
        assert_eq!(t(&["1e3", "2.5"]), Some("double"));
        assert_eq!(t(&["1.5e-04", "3.25e+01"]), Some("double"));
        assert_eq!(t(&["007", "12"]), None);
        assert_eq!(t(&["007", "12", "13", "14"]), None);
        assert_eq!(t(&["true", "false"]), Some("boolean"));
        assert_eq!(t(&["1835-05-05"]), Some("date"));
        assert_eq!(t(&["1835-05-05T10:00:00Z"]), Some("dateTime"));
        assert_eq!(t(&["", " "]), None);
        assert_eq!(t(&["BE1", "2"]), None);
        // By most of them.
        assert_eq!(t(&["1", "2", "2.5", "NA"]), Some("decimal"));
        assert_eq!(t(&["NA", "2026-03-01", "2026-03-02"]), Some("date"));
    }

    #[test]
    fn numbers_with_a_decimal_comma() {
        let t = |v: &[&str]| {
            let mut commas = Commas::default();
            v.iter().for_each(|v| commas.add(v));
            commas.cast().map(|(c, e)| (c.datatype, c.kept, e))
        };
        let read = |datatype, kept, example: &str| Some((datatype, kept, example.to_owned()));
        assert_eq!(t(&["12", "", "23,689"]), read("decimal", 0, "23,689"));
        assert_eq!(t(&["1,5e3", "2,5"]), read("double", 0, "2,5"));
        assert_eq!(t(&["1,5", "2,5", "n/a"]), read("decimal", 1, "1,5"));
        assert_eq!(t(&["1,234,567", "2,5", "3,5"]), read("decimal", 1, "2,5"));
        // No commas, thousands with points, and lists.
        assert_eq!(t(&["12", "13"]), None);
        assert_eq!(t(&["1.234", "2,5"]), None);
        assert_eq!(t(&["1.234,5", "2.5"]), None);
        // Points between thousands (#2279).
        assert_eq!(t(&["2,5", "1.234,56"]), read("decimal", 0, "1.234,56"));
        assert_eq!(t(&["1.234,5", "2.000"]), read("decimal", 0, "1.234,5"));
        assert_eq!(t(&["a,b", "2,5"]), None);
    }

    #[test]
    fn names_become_classes_paths_and_terms() {
        assert_eq!(pascal("stations"), "Stations");
        assert_eq!(pascal("station name"), "StationName");
        assert_eq!(pascal("2024"), "Record2024");
        assert_eq!(path_part("Speed (km/h)"), "speed-km-h");
        assert_eq!(term("https://x/", "name"), "src:name");
        assert_eq!(
            term("https://x/", "speed (km/h)"),
            "<https://x/speed%20%28km%2Fh%29>"
        );
        assert_eq!(
            default_namespace("Stations 2024.csv"),
            "https://data.example.org/src/stations-2024/"
        );
    }
}
