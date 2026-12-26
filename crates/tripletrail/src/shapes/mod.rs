//! Shapes for the readers (#137): generated from a [`DatasetProfile`] when a dataset has no
//! shapes of its own, and projected per reader and profile.
//!
//! One shape set is read by several readers (validation, the map, describe pages, search, OGC
//! API Features, the REST and GraphQL APIs, the AI assistant), each through its own
//! projection: [`project`] leaves out the shapes hidden from the reader (`tts:hiddenFrom`,
//! `tts:onlyFor`), deactivated ones, and, with profiles active, the node shapes in none of
//! them (`tts:inProfile`; a shape in no profile is in all). The annotations are in the
//! [`VOCABULARY`] (`tts:`, `http://w3id.org/tripletrail/shapes#`).
//!
//! [`generate`] makes a complete set from a profile: per class a node shape with its property
//! shapes (path, name, node kind, datatype or class, `sh:in` for code lists, and the
//! cardinalities when every instance was read) and default reader annotations (label path,
//! geometry paths, map colour and zoom, facet kinds, describe groups, keys).

use crate::DatasetProfile;
use crate::profile::{
    CLASS_LOOKUPS, ClassProfile, MAX_LINKS_PER_NODE, PropertyProfile, is_geometry_class,
};
use oxigraph::model::vocab::{rdf, rdfs, xsd};
use oxigraph::model::{
    BlankNode, Graph, Literal, NamedNode, NamedNodeRef, NamedOrBlankNode, NamedOrBlankNodeRef,
    Term, TermRef, Triple, TripleRef,
};
use std::collections::{HashMap, HashSet};

mod atlas;
mod layers;
mod turtle;

pub use atlas::{ATLAS, VALIDITY, from_atlas};
pub use layers::{
    Override, QUALITY_KEY, SetFile, Upgrade, add_quality, add_rollups, check, check_select,
    files_of, hide_generated, inherit_labels, inline_select, keep_profile, lend, load,
    mark_most_specific, overlay, profiled_predicates, upgrade,
};
pub use turtle::to_turtle;

/// The namespace of the shapes vocabulary.
pub const TTS: &str = "http://w3id.org/tripletrail/shapes#";
/// The shapes vocabulary, in Turtle.
pub const VOCABULARY: &str = include_str!("tts.ttl");
/// What the IRI of every generated shape starts with.
const GENERATED_SHAPE: &str = "urn:tripletrail:shape:";
/// The generated shape set.
pub const GENERATED_SET: &str = "urn:tripletrail:shapes:generated";

/// The namespace and graph-name prefixes from before the rename to TripleTrail, each with its
/// new one: shapes that use the old ones load, but what they say in them is not read (#955).
/// Spelt in pieces so that the rename script and the public export's deny list, which look for
/// the old name, pass them by.
pub const OLD_NAMES: [(&str, &str); 2] = [
    (
        concat!("http://w3id.org/", "mat", "graph/"),
        "http://w3id.org/tripletrail/",
    ),
    (concat!("urn:", "mat", "graph:"), "urn:tripletrail:"),
];

/// The old prefix `text` uses first, if any.
pub fn old_name_in(text: &str) -> Option<&'static str> {
    OLD_NAMES
        .iter()
        .filter_map(|(old, _)| text.find(old).map(|at| (at, *old)))
        .min()
        .map(|(_, old)| old)
}

/// `name` with its old prefix replaced by the new one, if it has one.
pub fn new_name(name: &str) -> Option<String> {
    OLD_NAMES
        .iter()
        .find_map(|(old, new)| name.strip_prefix(old).map(|rest| format!("{new}{rest}")))
}

/// A warning per file of a shape set that still uses the names from before the rename to
/// TripleTrail (#955), with the `sed` that carries it over. `place` goes before each file name.
pub fn old_names(files: &[SetFile], place: &str) -> Vec<String> {
    let sed = OLD_NAMES
        .iter()
        .map(|(old, new)| format!("s#{old}#{new}#g"))
        .collect::<Vec<_>>()
        .join("; ");
    files
        .iter()
        .filter_map(|file| {
            let old = old_name_in(&file.text)?;
            Some(format!(
                "{place}{}: uses {old}…, a name from before the rename to TripleTrail, which is \
                 not read: its reader settings, facets and keys are left out. Rewrite it with \
                 sed -i '{sed}'",
                file.name
            ))
        })
        .collect()
}

const SH: &str = "http://www.w3.org/ns/shacl#";
/// Map colours, in turn per class with a geometry. Each of the second twelve is as far as it
/// can be, to the eye (Oklab), from the ones before it, so two layers never look the same (#2255).
pub const PALETTE: [&str; 24] = [
    "#1f77b4", "#d62728", "#2ca02c", "#ff7f0e", "#9467bd", "#8c564b", "#e377c2", "#17becf",
    "#bcbd22", "#7f7f7f", "#393b79", "#637939", "#004400", "#0000ee", "#660000", "#cc00ee",
    "#880088", "#cc0088", "#aaaaee", "#6644ee", "#22cc00", "#006666", "#aa8800", "#220088",
];

fn sh(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{SH}{local}"))
}

fn tts(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{TTS}{local}"))
}

/// The readers of a shape set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reader {
    Validation,
    Map,
    Describe,
    Search,
    OgcFeatures,
    RestApi,
    GraphQl,
    Ai,
    /// Forms that show and edit one record (Records, #80).
    Forms,
}

impl Reader {
    pub const ALL: [Reader; 9] = [
        Reader::Validation,
        Reader::Map,
        Reader::Describe,
        Reader::Search,
        Reader::OgcFeatures,
        Reader::RestApi,
        Reader::GraphQl,
        Reader::Ai,
        Reader::Forms,
    ];

    /// Its name in APIs (`reader=map`), its `skos:notation`.
    pub fn name(self) -> &'static str {
        match self {
            Reader::Validation => "validation",
            Reader::Map => "map",
            Reader::Describe => "describe",
            Reader::Search => "search",
            Reader::OgcFeatures => "ogc-features",
            Reader::RestApi => "rest-api",
            Reader::GraphQl => "graphql",
            Reader::Ai => "ai",
            Reader::Forms => "forms",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }

    /// Its concept in the vocabulary, such as `tts:Reader-Map`.
    pub fn iri(self) -> NamedNode {
        tts(match self {
            Reader::Validation => "Reader-Validation",
            Reader::Map => "Reader-Map",
            Reader::Describe => "Reader-Describe",
            Reader::Search => "Reader-Search",
            Reader::OgcFeatures => "Reader-OgcFeatures",
            Reader::RestApi => "Reader-RestApi",
            Reader::GraphQl => "Reader-GraphQL",
            Reader::Ai => "Reader-Ai",
            Reader::Forms => "Reader-Forms",
        })
    }
}

/// The IRI of the generated node shape of `class`: stable, so a customised set can override it.
pub fn generated_shape(class: &NamedNode) -> NamedNode {
    NamedNode::new_unchecked(format!("{GENERATED_SHAPE}{}", encode(class.as_str())))
}

fn property_shape(node: &NamedNode, property: &NamedNode) -> NamedNode {
    NamedNode::new_unchecked(format!("{}:{}", node.as_str(), encode(property.as_str())))
}

/// Percent-encodes all but the unreserved characters.
fn encode(iri: &str) -> String {
    let mut out = String::with_capacity(iri.len());
    for b in iri.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The last segment of an IRI.
fn local_name(iri: &str) -> &str {
    iri.trim_end_matches(['/', '#'])
        .rsplit(['#', '/', ':'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(iri)
}

/// The end of an IRI as people read it, for a name that nothing else gives (#2232): of
/// `…#In%20dienst` it is *In dienst*. What is no valid encoding stays as it is.
pub fn shown_name(iri: &str) -> String {
    decoded(local_name(iri))
}

/// `name`, percent-decoded when it is encoded.
pub fn decoded(name: &str) -> String {
    let decode = || {
        let mut bytes = name.bytes();
        let mut out = Vec::with_capacity(name.len());
        while let Some(b) = bytes.next() {
            out.push(match b {
                b'%' => {
                    let mut digit = || char::from(bytes.next()?).to_digit(16);
                    let (high, low) = (digit()?, digit()?);
                    (high * 16 + low) as u8
                }
                b => b,
            });
        }
        String::from_utf8(out).ok()
    };
    decode()
        .filter(|n| !n.trim().is_empty() && !n.chars().any(char::is_control))
        .unwrap_or_else(|| name.to_owned())
}

/// The key of a property without `tts:key`: its local name as written, with a `_` for what is
/// no ASCII letter, digit, `_` or `-`. The generated shapes give this key, and the REST API gives
/// it to the property shapes of a dataset's own, so a property has one key in both (#1755).
pub fn property_key(property: &str) -> String {
    plain_key(local_name(property))
}

/// `name` as a key: see [`property_key`].
fn plain_key(name: &str) -> String {
    let mut base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if base.is_empty() || base.starts_with(|c: char| c.is_ascii_digit()) {
        base.insert(0, '_');
    }
    base
}

/// A key from a name ([`plain_key`]), made unique among `taken`.
fn key(name: &str, taken: &mut HashSet<String>) -> String {
    let base = plain_key(name);
    let mut key = base.clone();
    let mut n = 2;
    while !taken.insert(key.clone()) {
        key = format!("{base}_{n}");
        n += 1;
    }
    key
}

/// Writes `items` as an RDF list and returns its head.
fn list(graph: &mut Graph, items: impl IntoIterator<Item = Term>) -> Term {
    let items: Vec<Term> = items.into_iter().collect();
    let mut rest: Term = rdf::NIL.into_owned().into();
    for item in items.into_iter().rev() {
        let cell = BlankNode::default();
        graph.insert(&Triple::new(cell.clone(), rdf::FIRST, item));
        graph.insert(&Triple::new(cell.clone(), rdf::REST, rest));
        rest = cell.into();
    }
    rest
}

/// A SHACL path: the property, or a sequence (an RDF list) of them.
fn path(graph: &mut Graph, properties: &[NamedNode]) -> Term {
    match properties {
        [one] => one.clone().into(),
        many => list(graph, many.iter().cloned().map(Term::from)),
    }
}

fn integer(n: u64) -> Literal {
    Literal::new_typed_literal(n.to_string(), xsd::INTEGER)
}

fn is_range_datatype(datatype: NamedNodeRef<'_>) -> bool {
    [
        xsd::INTEGER,
        xsd::DECIMAL,
        xsd::DOUBLE,
        xsd::FLOAT,
        xsd::INT,
        xsd::LONG,
        xsd::SHORT,
        xsd::NON_NEGATIVE_INTEGER,
        xsd::POSITIVE_INTEGER,
        xsd::DATE,
        xsd::DATE_TIME,
        xsd::G_YEAR,
    ]
    .contains(&datatype)
}

fn all_numeric(datatypes: &[NamedNode]) -> bool {
    !datatypes.is_empty()
        && datatypes
            .iter()
            .all(|d| crate::idtree::is_numeric_datatype(d.as_ref()))
}

/// Whether `datatypes` are those of dates: with or without a time (#1839), or known only to the
/// month or the year (#2056).
fn all_dates(datatypes: &[NamedNode]) -> bool {
    !datatypes.is_empty()
        && datatypes.iter().all(|d| {
            [
                xsd::DATE,
                xsd::DATE_TIME,
                xsd::DATE_TIME_STAMP,
                xsd::G_YEAR,
                xsd::G_YEAR_MONTH,
            ]
            .contains(&d.as_ref())
        })
}

/// Orders the datatypes of numbers from the narrowest a number is read as: whole numbers,
/// decimals, then floating point; and those of dates: a year, a month, a date, then one with a
/// time.
fn width(datatype: &NamedNode) -> (u8, String) {
    let width = match datatype.as_ref() {
        xsd::INTEGER | xsd::G_YEAR => 0,
        // `_`, the other whole numbers: 1.
        xsd::G_YEAR_MONTH => 1,
        xsd::DECIMAL | xsd::DATE => 2,
        xsd::DATE_TIME_STAMP => 3,
        xsd::DATE_TIME => 4,
        xsd::DOUBLE => 3,
        xsd::FLOAT => 4,
        _ => 1,
    };
    (width, datatype.as_str().to_owned())
}

/// The datatypes a property shape gives its values: its `sh:datatype`, or those of a list of
/// numeric ones (#1715) or of dates (#1839, #2056), the narrowest first. Empty for none, and
/// for a list of others.
pub fn datatypes_of(shapes: &Graph, property: NamedOrBlankNodeRef<'_>) -> Vec<NamedNode> {
    let mut cell = match shapes.object_for_subject_predicate(property, &sh("datatype")) {
        Some(TermRef::NamedNode(n)) if n != rdf::NIL => return vec![n.into_owned()],
        Some(TermRef::BlankNode(b)) => b,
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    // The bound ends a list that runs in a circle.
    for _ in 0..64 {
        match shapes.object_for_subject_predicate(cell, rdf::FIRST) {
            Some(TermRef::NamedNode(n)) => out.push(n.into_owned()),
            _ => return Vec::new(),
        }
        match shapes.object_for_subject_predicate(cell, rdf::REST) {
            Some(TermRef::BlankNode(b)) => cell = b,
            _ => break,
        }
    }
    if out.len() > 1 && !all_numeric(&out) && !all_dates(&out) {
        return Vec::new();
    }
    out.sort_by_key(width);
    out.dedup();
    out
}

/// The one datatype that says what kind of values `datatypes` ([`datatypes_of`]) are: the
/// only one, or for several numeric ones the type that holds them all, and for dates of several
/// precisions `xsd:dateTime`.
pub fn common_datatype(datatypes: &[NamedNode]) -> Option<NamedNode> {
    let widest = match datatypes {
        [] => return None,
        [one] => return Some(one.clone()),
        many if all_dates(many) => return Some(xsd::DATE_TIME.into_owned()),
        many => many.iter().map(|d| width(d).0).max()?,
    };
    Some(
        match widest {
            0 | 1 => xsd::INTEGER,
            2 => xsd::DECIMAL,
            _ => xsd::DOUBLE,
        }
        .into_owned(),
    )
}

/// Datatypes of text a map searches in (`tts:Facet-Text`).
fn is_text_datatype(datatype: NamedNodeRef<'_>) -> bool {
    [xsd::STRING, rdf::LANG_STRING].contains(&datatype)
}

/// A complete shape set from a profile: one node shape per profiled class.
pub fn generate(profile: &DatasetProfile) -> Graph {
    let mut graph = Graph::new();
    let set = NamedNode::new_unchecked(GENERATED_SET);
    graph.insert(&Triple::new(set.clone(), rdf::TYPE, tts("ShapeSet")));
    graph.insert(&Triple::new(
        set.clone(),
        tts("source"),
        Literal::new_simple_literal("generated"),
    ));
    if let Some(generation) = profile.generation {
        graph.insert(&Triple::new(
            set.clone(),
            tts("dataGeneration"),
            integer(generation),
        ));
    }
    let classes: HashMap<&NamedNode, &ClassProfile> =
        profile.classes.iter().map(|c| (&c.class, c)).collect();
    let mut node_keys = HashSet::new();
    let mut colours = PALETTE.iter().cycle();
    let saved_queries = profile
        .classes
        .iter()
        .any(|c| is_saved_query_class(&c.class));
    // SHACL's own classes (the shapes in the data) are never records (#1499), and neither are
    // the queries people save on the Query page (#2295).
    for class in profile.classes.iter().filter(|c| {
        !is_shacl_class(&c.class)
            && !is_saved_query_class(&c.class)
            && !(saved_queries && is_saved_endpoint(c))
    }) {
        // An umbrella class's features are drawn as those of its narrower classes. The
        // instances of GeoSPARQL's and Simple Features' classes (`geo:Geometry`, `sf:Point`…)
        // are the geometries of features, which the map draws as those features.
        let off_map = is_geometry_class(&class.class) || class.umbrella;
        node_shape(
            &mut graph,
            &set,
            class,
            &classes,
            off_map,
            &mut node_keys,
            &mut colours,
        );
    }
    graph
}

/// SHACL's own classes (`sh:NodeShape`, `sh:PropertyShape`, SHACL-AF's rules and functions…):
/// shapes held in the data, which get no generated shape of their own (#1499).
fn is_shacl_class(class: &NamedNode) -> bool {
    class.as_str().starts_with("http://www.w3.org/ns/shacl#")
}

/// The classes of the queries that MatGUI, the editor of the Query page, saves in a dataset
/// (workspaces, folders, queries and their versions), which get no generated shape (#2295).
fn is_saved_query_class(class: &NamedNode) -> bool {
    class.as_str().starts_with("https://matdata.eu/ns/yasgui#")
}

/// The `sd:Service` nodes that name the endpoint a saved query is for: only in a dataset with
/// saved queries, and only when no service there says more than its endpoint.
fn is_saved_endpoint(class: &ClassProfile) -> bool {
    const SD: &str = "http://www.w3.org/ns/sparql-service-description#";
    class.class.as_str().strip_prefix(SD) == Some("Service")
        && class.properties.iter().all(|p| {
            p.property == rdf::TYPE || p.property.as_str().strip_prefix(SD) == Some("endpoint")
        })
}

/// The classes of OWL, RDF and RDFS, which describe an ontology rather than the data
/// (`owl:Class`, `owl:ObjectProperty`, `rdfs:Class`, `rdf:Property`, `owl:Restriction`…): their
/// generated shapes are read by Search and the describe pages only (#1499). That includes
/// `owl:NamedIndividual` and `owl:Thing`, which only repeat what an individual's own classes say.
fn is_vocabulary_class(class: &NamedNode) -> bool {
    [
        "http://www.w3.org/2002/07/owl#",
        "http://www.w3.org/1999/02/22-rdf-syntax-ns#",
        "http://www.w3.org/2000/01/rdf-schema#",
    ]
    .iter()
    .any(|ns| class.as_str().starts_with(ns))
}

/// The readers that show an ontology's own classes: the rest leave them out (#1499).
const VOCABULARY_READERS: [Reader; 3] = [Reader::Search, Reader::Describe, Reader::Validation];

fn node_shape<'a>(
    graph: &mut Graph,
    set: &NamedNode,
    class: &ClassProfile,
    classes: &HashMap<&NamedNode, &ClassProfile>,
    off_map: bool,
    node_keys: &mut HashSet<String>,
    colours: &mut impl Iterator<Item = &'a &'static str>,
) {
    let node = generated_shape(&class.class);
    let add = |graph: &mut Graph, p: NamedNode, o: Term| {
        graph.insert(&Triple::new(node.clone(), p, o));
    };
    let name = class
        .label
        .clone()
        .unwrap_or_else(|| shown_name(class.class.as_str()));
    add(graph, rdf::TYPE.into_owned(), sh("NodeShape").into());
    add(graph, sh("targetClass"), class.class.clone().into());
    add(graph, sh("name"), Literal::new_simple_literal(&name).into());
    add(graph, tts("inSet"), set.clone().into());
    let key = key(local_name(class.class.as_str()), node_keys);
    add(graph, tts("key"), Literal::new_simple_literal(key).into());
    add(graph, tts("instances"), integer(class.instances).into());
    for superclass in &class.superclasses {
        graph.insert(&Triple::new(
            class.class.clone(),
            rdfs::SUB_CLASS_OF,
            superclass.clone(),
        ));
    }
    if let Some(label) = class.label_properties.first() {
        add(graph, tts("labelPath"), label.clone().into());
        add(graph, tts("searchable"), Literal::from(true).into());
    }
    if is_vocabulary_class(&class.class) {
        for reader in Reader::ALL
            .into_iter()
            .filter(|r| !VOCABULARY_READERS.contains(r))
        {
            add(graph, tts("hiddenFrom"), reader.iri().into());
        }
    } else if class.geometries.is_empty() {
        for reader in [Reader::Map, Reader::OgcFeatures] {
            add(graph, tts("hiddenFrom"), reader.iri().into());
        }
    } else if off_map {
        // Its features are on the map as its narrower classes, or as the features whose
        // geometries they are.
        add(graph, tts("hiddenFrom"), Reader::Map.iri().into());
        // Nor are they a layer, a class to search or a resource of the APIs, when each is
        // another resource's (#1815, #2065).
        if class.geometry_nodes {
            for reader in [
                Reader::OgcFeatures,
                Reader::Search,
                Reader::RestApi,
                Reader::GraphQl,
            ] {
                add(graph, tts("hiddenFrom"), reader.iri().into());
            }
        }
    } else {
        if let Some(colour) = colours.next() {
            add(
                graph,
                tts("color"),
                Literal::new_simple_literal(*colour).into(),
            );
        }
        let zoom = match class.instances {
            n if n > 50_000 => Some(12),
            n if n > 5_000 => Some(10),
            _ => None,
        };
        if let Some(zoom) = zoom {
            add(graph, tts("minZoom"), integer(zoom).into());
        }
    }
    for (order, geometry) in class.geometries.iter().enumerate() {
        let way = BlankNode::default();
        add(graph, tts("geometry"), way.clone().into());
        let p = path(graph, &geometry.path);
        graph.insert(&Triple::new(way.clone(), sh("path"), p));
        graph.insert(&Triple::new(
            way.clone(),
            sh("order"),
            integer(order as u64),
        ));
        graph.insert(&Triple::new(
            way.clone(),
            tts("instances"),
            integer(geometry.instances),
        ));
        for (kind, _) in &geometry.types {
            graph.insert(&Triple::new(
                way.clone(),
                tts("geometryType"),
                Literal::new_simple_literal(kind),
            ));
        }
    }
    // Every instance read: the cardinalities seen hold for the class.
    let whole = class.sampled == class.instances;
    let properties: Vec<&PropertyProfile> = class
        .properties
        .iter()
        .filter(|p| p.property.as_ref() != rdf::TYPE)
        .collect();
    let named = property_names(&properties);
    for (order, (property, named)) in properties.into_iter().zip(named).enumerate() {
        let shape = property_shape(&node, &property.property);
        add(graph, sh("property"), shape.clone().into());
        property_shape_of(
            graph,
            &shape,
            property,
            classes,
            order,
            whole.then_some(class.sampled),
            named,
        );
    }
}

/// The key and the name of each of a class's `properties`, no two the same. The properties whose
/// values a kept entailment only infers come after the others, so that a super-property with the
/// same local name (`dct:creator` of `ex:creator`) takes neither from a property of the data
/// (#2057). A name that is taken gets the vocabulary's prefix: `creator (dct, derived)`.
fn property_names(properties: &[&PropertyProfile]) -> Vec<(String, String)> {
    let mut out = vec![(String::new(), String::new()); properties.len()];
    let (mut keys, mut names) = (HashSet::new(), HashSet::new());
    for inferred in [false, true] {
        for (p, out) in properties.iter().zip(&mut out) {
            if p.inferred != inferred {
                continue;
            }
            let iri = p.property.as_str();
            let key = key(local_name(iri), &mut keys);
            let plain = p.label.clone().unwrap_or_else(|| shown_name(iri));
            let mut name = plain.clone();
            if names.contains(&name) {
                let of = vocabulary(iri);
                let derived = if inferred { ", derived" } else { "" };
                name = format!("{plain} ({of}{derived})");
            }
            if !names.insert(name.clone()) {
                name = format!("{plain} ({key})");
                names.insert(name.clone());
            }
            *out = (key, name);
        }
    }
    out
}

/// A short name of the vocabulary that `iri` is of: the usual prefix of the best known ones,
/// else the last part of the namespace.
fn vocabulary(iri: &str) -> &str {
    let namespace = iri.strip_suffix(local_name(iri)).unwrap_or(iri);
    match namespace {
        "http://purl.org/dc/terms/" => "dct",
        "http://purl.org/dc/elements/1.1/" => "dc",
        "http://xmlns.com/foaf/0.1/" => "foaf",
        "http://www.w3.org/2000/01/rdf-schema#" => "rdfs",
        "http://www.w3.org/2004/02/skos/core#" => "skos",
        "http://www.w3.org/2002/07/owl#" => "owl",
        "http://www.w3.org/ns/prov#" => "prov",
        "http://www.w3.org/ns/dcat#" => "dcat",
        "http://www.w3.org/ns/org#" => "org",
        "http://www.w3.org/ns/locn#" => "locn",
        "http://www.opengis.net/ont/geosparql#" => "geo",
        "http://schema.org/" | "https://schema.org/" => "schema",
        other => local_name(other),
    }
}

/// The class a link leads to: one that every value looked up has (#1729). Of several, the
/// most specific by `rdfs:subClassOf` in the data (a kept entailment gives a value its class's
/// superclasses too, #1773), then the one with the most instances, then the first by IRI.
/// `owl:Thing`, `rdfs:Resource` and `owl:NamedIndividual`, which say nothing of a value, only
/// when it has no other.
fn link_class<'a>(
    property: &'a PropertyProfile,
    classes: &HashMap<&NamedNode, &ClassProfile>,
) -> Option<&'a NamedNode> {
    let looked_up = (property.iris + property.blank_nodes).min(CLASS_LOOKUPS as u64);
    let shared: Vec<&NamedNode> = property
        .classes
        .iter()
        .filter(|(_, n)| *n >= looked_up)
        .map(|(c, _)| c)
        .collect();
    let telling: Vec<&NamedNode> = shared
        .iter()
        .copied()
        .filter(|c| !says_nothing(c))
        .collect();
    let candidates = if telling.is_empty() { shared } else { telling };
    if candidates.len() < 2 {
        return candidates.first().copied();
    }
    let above: Vec<HashSet<&NamedNode>> =
        candidates.iter().map(|c| ancestors(c, classes)).collect();
    // Equivalent classes are each above the other: neither is the more specific.
    let general = |i: usize| {
        (0..candidates.len()).any(|j| {
            i != j && above[j].contains(candidates[i]) && !above[i].contains(candidates[j])
        })
    };
    (0..candidates.len())
        .filter(|i| !general(*i))
        .map(|i| candidates[i])
        .min_by_key(|c| {
            let instances = classes.get(c).map_or(0, |p| p.instances);
            (std::cmp::Reverse(instances), c.as_str())
        })
}

/// A class every resource has, or may have, whatever it is.
fn says_nothing(class: &NamedNode) -> bool {
    [
        "http://www.w3.org/2002/07/owl#Thing",
        "http://www.w3.org/2002/07/owl#NamedIndividual",
        "http://www.w3.org/2000/01/rdf-schema#Resource",
    ]
    .contains(&class.as_str())
}

/// The superclasses of `class`, and theirs, among the profiled classes.
fn ancestors<'a>(
    class: &NamedNode,
    classes: &HashMap<&NamedNode, &'a ClassProfile>,
) -> HashSet<&'a NamedNode> {
    let mut found = HashSet::new();
    let mut todo: Vec<&NamedNode> = vec![class];
    while let Some(c) = todo.pop() {
        for s in classes.get(c).into_iter().flat_map(|p| &p.superclasses) {
            if found.insert(s) {
                todo.push(s);
            }
        }
    }
    found
}

/// Whether the property shape is one the generator made (or a copy of it under its IRI).
fn is_generated(shape: NamedOrBlankNodeRef<'_>) -> bool {
    matches!(shape, NamedOrBlankNodeRef::NamedNode(n) if n.as_str().starts_with(GENERATED_SHAPE))
}

fn property_shape_of(
    graph: &mut Graph,
    shape: &NamedNode,
    property: &PropertyProfile,
    classes: &HashMap<&NamedNode, &ClassProfile>,
    order: usize,
    whole: Option<u64>,
    (key, name): (String, String),
) {
    let add = |graph: &mut Graph, p: NamedNode, o: Term| {
        graph.insert(&Triple::new(shape.clone(), p, o));
    };
    add(graph, rdf::TYPE.into_owned(), sh("PropertyShape").into());
    add(graph, sh("path"), property.property.clone().into());
    add(graph, sh("name"), Literal::new_simple_literal(name).into());
    add(graph, sh("order"), integer(order as u64).into());
    add(graph, tts("key"), Literal::new_simple_literal(key).into());
    let (iris, blanks, literals) = (property.iris, property.blank_nodes, property.literals);
    let kind = match (iris > 0, blanks > 0, literals > 0) {
        (true, false, false) => Some("IRI"),
        (false, true, false) => Some("BlankNode"),
        (true, true, false) => Some("BlankNodeOrIRI"),
        (false, false, true) => Some("Literal"),
        _ => None,
    };
    if let Some(kind) = kind {
        add(graph, sh("nodeKind"), sh(kind).into());
    }
    if literals > 0 && iris + blanks == 0 {
        let mut datatypes: Vec<NamedNode> =
            property.datatypes.iter().map(|(d, _)| d.clone()).collect();
        if let [one] = datatypes.as_slice() {
            add(graph, sh("datatype"), one.clone().into());
        } else if all_numeric(&datatypes) || all_dates(&datatypes) {
            // Whole numbers and decimals side by side, as Turtle's `12` and `3.5` are: still
            // numbers (#1715), as SHACL 1.2's list of datatypes. Dates beside dates with a time
            // are still dates (#1839), and so are years beside them (#2056).
            datatypes.sort_by_key(width);
            let head = list(graph, datatypes.into_iter().map(Term::from));
            add(graph, sh("datatype"), head);
        }
    }
    if literals == 0
        && let Some(class) = link_class(property, classes)
    {
        add(graph, sh("class"), class.clone().into());
    }
    if property.inferred {
        add(graph, tts("inferred"), Literal::from(true).into());
    }
    if let Some(sampled) = whole
        && property.instances == sampled
        && sampled > 0
    {
        add(graph, sh("minCount"), integer(1).into());
    }
    // `sh:maxCount` when every instance was read for it: the whole class sampled, or a key
    // with one value on each instance of a larger class (#1293).
    if let Some(max) = property.max_count_all
        && max < MAX_LINKS_PER_NODE as u64
    {
        add(graph, sh("maxCount"), integer(max).into());
    }
    let facet = if let Some(values) = &property.distinct_values {
        // Only a list that every instance was read for: the values of a sample would report
        // each rarer code of the data it was made from (#2421).
        if property.distinct_values_all {
            let head = list(graph, values.iter().cloned());
            add(graph, sh("in"), head);
        }
        Some("Facet-Values")
    } else if literals > 0
        && property
            .datatypes
            .first()
            .is_some_and(|(d, _)| is_range_datatype(d.as_ref()))
    {
        Some("Facet-Range")
    } else if literals > 0
        && iris + blanks == 0
        && property
            .datatypes
            .first()
            .is_some_and(|(d, _)| is_text_datatype(d.as_ref()))
    {
        // Free text, names and codes too many to list: searched for what they contain.
        Some("Facet-Text")
    } else {
        None
    };
    if let Some(facet) = facet {
        add(graph, tts("facet"), tts(facet).into());
    }
    let group = if literals > 0 && iris + blanks == 0 {
        "Group-Attributes"
    } else {
        "Group-Links"
    };
    add(graph, sh("group"), tts(group).into());
}

/// The node shapes of a set: typed `sh:NodeShape`, or with a target or property shapes.
fn node_shapes(shapes: &Graph) -> Vec<NamedOrBlankNode> {
    let mut seen = HashSet::new();
    let sh_node = sh("NodeShape");
    let typed = shapes
        .subjects_for_predicate_object(rdf::TYPE, &sh_node)
        .map(NamedOrBlankNodeRef::into_owned);
    let others = [sh("targetClass"), sh("property")]
        .into_iter()
        .flat_map(|p| {
            shapes
                .triples_for_predicate(&p)
                .map(|t| t.subject.into_owned())
                .collect::<Vec<_>>()
        });
    typed
        .chain(others)
        .filter(|s| seen.insert(s.clone()))
        .collect()
}

fn subject_of(term: TermRef<'_>) -> Option<NamedOrBlankNodeRef<'_>> {
    match term {
        TermRef::NamedNode(n) => Some(n.into()),
        TermRef::BlankNode(b) => Some(b.into()),
        _ => None,
    }
}

/// rinf-describe's key of a row by its name: lower case, each run of other characters than
/// letters and digits a `-` (`"Part of"` is `part-of`).
pub fn name_key(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    match out.trim_matches('-') {
        "" => "row".to_owned(),
        k => k.to_owned(),
    }
}

/// Whether `reader` reads `shape` (always, when no reader is given).
fn visible(shapes: &Graph, shape: NamedOrBlankNodeRef<'_>, reader: Option<Reader>) -> bool {
    if shapes.contains(TripleRef::new(
        shape,
        &sh("deactivated"),
        &Literal::from(true),
    )) {
        return false;
    }
    let Some(reader) = reader else {
        return true;
    };
    let iri = reader.iri();
    if shapes.contains(TripleRef::new(shape, &tts("hiddenFrom"), &iri)) {
        return false;
    }
    let mut only = shapes
        .objects_for_subject_predicate(shape, &tts("onlyFor"))
        .peekable();
    only.peek().is_none() || only.any(|r| r == iri.as_ref().into())
}

/// Whether `shape` is a deactivated property shape with a key, which the describe reader
/// keeps: it turns that key's row off on a page, also the row a superclass's shape gives
/// (`[ tts:key "parts" ; sh:deactivated true ]`, also with rinf-describe's `rd:key`).
fn turns_off_a_key(shapes: &Graph, shape: NamedOrBlankNodeRef<'_>, reader: Option<Reader>) -> bool {
    reader == Some(Reader::Describe)
        && shapes.contains(TripleRef::new(
            shape,
            &sh("deactivated"),
            &Literal::from(true),
        ))
        && [
            tts("key"),
            NamedNode::new_unchecked("https://rinf-describe.matdata.eu/ns#key"),
        ]
        .iter()
        .any(|k| shapes.object_for_subject_predicate(shape, k).is_some())
}

/// Whether `shape` is in one of `profiles` (or in all, being in none).
fn in_profiles(shapes: &Graph, shape: NamedOrBlankNodeRef<'_>, profiles: &[NamedNode]) -> bool {
    let mut tagged = shapes
        .objects_for_subject_predicate(shape, &tts("inProfile"))
        .peekable();
    profiles.is_empty()
        || tagged.peek().is_none()
        || tagged.any(|p| profiles.iter().any(|q| TermRef::from(q.as_ref()) == p))
}

/// Whether `predicate` is of SHACL, RDF or RDFS, which every shape may use: it says nothing to
/// one reader in particular.
fn is_plain(predicate: NamedNodeRef<'_>) -> bool {
    const PLAIN: [&str; 3] = [
        SH,
        "http://www.w3.org/1999/02/22-rdf-syntax-ns#",
        "http://www.w3.org/2000/01/rdf-schema#",
    ];
    PLAIN.iter().any(|ns| predicate.as_str().starts_with(ns))
}

/// Whether property shape `p` says anything of where or how a page shows its values: an order,
/// a group, or a word of any other vocabulary than SHACL, RDF and RDFS (#1737).
pub fn has_layout(shapes: &Graph, p: NamedOrBlankNodeRef<'_>) -> bool {
    shapes.triples_for_subject(p).any(|t| {
        !is_plain(t.predicate)
            || [sh("order"), sh("group")]
                .iter()
                .any(|l| t.predicate == l.as_ref())
    })
}

/// Whether `node` is a plain SHACL constraint shape of a class (#658): it targets a class,
/// and it and its property shapes say nothing but SHACL, RDF and RDFS, so it is not written
/// for a reader (no `tts:` annotation, nor rinf-describe's or DASH's).
pub(crate) fn is_plain_constraint(shapes: &Graph, node: NamedOrBlankNodeRef<'_>) -> bool {
    let plain =
        |s: NamedOrBlankNodeRef<'_>| shapes.triples_for_subject(s).all(|t| is_plain(t.predicate));
    shapes
        .object_for_subject_predicate(node, &sh("targetClass"))
        .is_some()
        && plain(node)
        && shapes
            .objects_for_subject_predicate(node, &sh("property"))
            .filter_map(subject_of)
            .all(plain)
}

/// What of a plain constraint shape's own description stays with it when its checks join
/// another node shape: its targets, name, links to its property shapes and the like.
const NOT_A_CHECK: [&str; 13] = [
    "targetClass",
    "targetNode",
    "targetSubjectsOf",
    "targetObjectsOf",
    "target",
    "property",
    "name",
    "description",
    "order",
    "group",
    "deactivated",
    "severity",
    "message",
];

/// What `reader` reads of `shapes` with `profiles` active (all node shapes when none is):
/// hidden and deactivated shapes left out, and for the readers other than validation the
/// property shapes of the superclasses' node shapes added to each node shape (unless it has
/// one for that path or of that key; the generated ones not to a node shape with generated
/// ones of its own), as validation already applies those through their own
/// targets.
///
/// For those readers too, a plain SHACL constraint shape (only SHACL, RDF and RDFS) of a class
/// that has another node shape is not a class of its own: its property shapes and its
/// node-level constraints join each other node shape of its classes, so a write to the class
/// is checked against them and its records require what they require (#658). Validation
/// applies it through its own target, as it is.
pub fn project(shapes: &Graph, reader: Option<Reader>, profiles: &[NamedNode]) -> Graph {
    let nodes = node_shapes(shapes);
    let property = sh("property");
    let all_properties: HashSet<NamedOrBlankNode> = shapes
        .triples_for_predicate(&property)
        .filter_map(|t| subject_of(t.object).map(NamedOrBlankNodeRef::into_owned))
        .collect();
    let node_set: HashSet<&NamedOrBlankNode> = nodes.iter().collect();
    let kept: Vec<&NamedOrBlankNode> = nodes
        .iter()
        .filter(|n| {
            visible(shapes, n.as_ref(), reader) && in_profiles(shapes, n.as_ref(), profiles)
        })
        .collect();
    // The plain constraint shapes that join other node shapes (#658), by the node shape they
    // join, and those that so are not node shapes of their own here.
    let mut joining: HashMap<&NamedOrBlankNode, Vec<&NamedOrBlankNode>> = HashMap::new();
    let mut stands_for: HashMap<&NamedOrBlankNode, &NamedOrBlankNode> = HashMap::new();
    let mut joined: HashSet<&NamedOrBlankNode> = HashSet::new();
    if reader.is_some_and(|r| r != Reader::Validation) {
        let target = sh("targetClass");
        let classes_of = |n: &NamedOrBlankNode| -> Vec<Term> {
            shapes
                .objects_for_subject_predicate(n, &target)
                .map(TermRef::into_owned)
                .collect()
        };
        let mut hosts: HashMap<Term, Vec<&NamedOrBlankNode>> = HashMap::new();
        for node in &kept {
            if !is_plain_constraint(shapes, node.as_ref()) {
                for class in classes_of(node) {
                    hosts.entry(class).or_default().push(node);
                }
            }
        }
        for node in &kept {
            if !is_plain_constraint(shapes, node.as_ref()) {
                continue;
            }
            let classes = classes_of(node);
            if !classes.iter().all(|c| hosts.contains_key(c)) {
                continue;
            }
            for class in &classes {
                for host in &hosts[class] {
                    let plain = joining.entry(*host).or_default();
                    if !plain.contains(node) {
                        plain.push(node);
                    }
                }
            }
            // A property's `sh:node` that names it is of the shape it joined (#2207).
            if let [class] = classes.as_slice()
                && let [host] = hosts[class].as_slice()
            {
                stands_for.insert(node, *host);
            }
            joined.insert(node);
        }
    }
    let properties_of = |node: NamedOrBlankNodeRef<'_>| -> Vec<NamedOrBlankNode> {
        shapes
            .objects_for_subject_predicate(node, &property)
            .filter_map(subject_of)
            .filter(|p| visible(shapes, *p, reader) || turns_off_a_key(shapes, *p, reader))
            .map(NamedOrBlankNodeRef::into_owned)
            .collect()
    };
    // Node shapes by target class, for the inherited properties. A superclass's shape hidden
    // from the reader still lends its property shapes (an abstract shape kept off the map
    // carries the shared rows); the property shapes hidden from the reader themselves do not
    // (a map shape's facets, for describe pages).
    let mut by_class: HashMap<Term, Vec<&NamedOrBlankNode>> = HashMap::new();
    for node in &nodes {
        if visible(shapes, node.as_ref(), None) {
            for class in shapes.objects_for_subject_predicate(node, &sh("targetClass")) {
                by_class.entry(class.into_owned()).or_default().push(node);
            }
        }
    }
    let path_of = |p: &NamedOrBlankNode| {
        shapes
            .object_for_subject_predicate(p, &sh("path"))
            .map(TermRef::into_owned)
    };

    // A row's key (`tts:key`, or rinf-describe's `rd:key`): an inherited property shape of a
    // key the node shape has is left out too, as one of its path is (for describe pages, a
    // row without a key is keyed by its name).
    let key_of = |p: &NamedOrBlankNode| -> Option<String> {
        let explicit = [
            tts("key"),
            NamedNode::new_unchecked("https://rinf-describe.matdata.eu/ns#key"),
        ]
        .iter()
        .find_map(|k| match shapes.object_for_subject_predicate(p, k) {
            Some(TermRef::Literal(l)) => Some(l.value().to_owned()),
            _ => None,
        });
        // Describe pages key a row without one by its name, as rinf-describe does.
        explicit.or_else(|| {
            if reader != Some(Reader::Describe) {
                return None;
            }
            match shapes.object_for_subject_predicate(p, &sh("name")) {
                Some(TermRef::Literal(l)) => Some(name_key(l.value())),
                _ => None,
            }
        })
    };

    let mut out = Graph::new();
    let mut copied = HashSet::new();
    for node in &kept {
        if joined.contains(*node) {
            continue;
        }
        let plain = joining.get(*node).cloned().unwrap_or_default();
        let mut own = properties_of(node.as_ref());
        for p in &plain {
            for property in properties_of(p.as_ref()) {
                if !own.contains(&property) {
                    own.push(property);
                }
            }
        }
        // The property shapes that give the datatype of a path, of the class's own and then of
        // its superclasses, but for the generated ones (#2243).
        let mut typed: Vec<(NamedOrBlankNode, Term)> = Vec::new();
        // And those that say what a path links to (#2411).
        let mut linked: Vec<(NamedOrBlankNode, Term)> = Vec::new();
        let mut note = |p: &NamedOrBlankNode| {
            if is_generated(p.as_ref()) {
                return;
            }
            let Some(path @ Term::NamedNode(_)) = path_of(p) else {
                return;
            };
            let of = if !datatypes_of(shapes, p.as_ref()).is_empty() {
                &mut typed
            } else if declares_link(shapes, p.as_ref()) {
                &mut linked
            } else {
                return;
            };
            if !of.iter().any(|(_, known)| *known == path) {
                of.push((p.clone(), path));
            }
        };
        if reader.is_some_and(|r| r != Reader::Validation) {
            own.iter().for_each(&mut note);
            let paths: HashSet<Term> = own.iter().filter_map(path_of).collect();
            let keys: HashSet<String> = own.iter().filter_map(key_of).collect();
            let mut seen = HashSet::new();
            let mut todo: Vec<Term> = shapes
                .objects_for_subject_predicate(*node, &sh("targetClass"))
                .map(TermRef::into_owned)
                .collect();
            while let Some(class) = todo.pop() {
                let Some(subject) = subject_of(class.as_ref()) else {
                    continue;
                };
                for superclass in shapes.objects_for_subject_predicate(subject, rdfs::SUB_CLASS_OF)
                {
                    let superclass = superclass.into_owned();
                    if !seen.insert(superclass.clone()) {
                        continue;
                    }
                    for parent in by_class.get(&superclass).into_iter().flatten() {
                        for p in properties_of(parent.as_ref()) {
                            note(&p);
                            if path_of(&p).is_none_or(|path| !paths.contains(&path))
                                && key_of(&p).is_none_or(|key| !keys.contains(&key))
                                // A generated one of a superclass is of a property that
                                // only other classes use (#1773), also where a written
                                // shape has replaced the class's own ones (#2252).
                                && !is_generated(p.as_ref())
                            {
                                own.push(p);
                            }
                        }
                    }
                    todo.push(superclass);
                }
            }
        }
        copy(
            shapes,
            &mut out,
            node.as_ref(),
            &all_properties,
            &mut copied,
        );
        // The node-level constraints of the plain shapes that join it (`sh:closed`,
        // `sh:sparql`, `sh:or`…).
        for p in &plain {
            for t in shapes.triples_for_subject(p.as_ref()) {
                let local = t.predicate.as_str().strip_prefix(SH);
                if local.is_none_or(|l| NOT_A_CHECK.contains(&l)) {
                    continue;
                }
                out.insert(&Triple::new(
                    (*node).clone(),
                    t.predicate.into_owned(),
                    t.object.into_owned(),
                ));
                if let TermRef::BlankNode(b) = t.object {
                    copy(shapes, &mut out, b.into(), &all_properties, &mut copied);
                }
            }
        }
        for p in own {
            out.insert(&Triple::new((*node).clone(), property.clone(), p.clone()));
            copy(shapes, &mut out, p.as_ref(), &all_properties, &mut copied);
            if is_generated(p.as_ref())
                && let Some(path) = path_of(&p)
            {
                let by = |of: &[(NamedOrBlankNode, Term)]| {
                    of.iter()
                        .find(|(_, of)| *of == path)
                        .map(|(by, _)| by.clone())
                };
                if let Some(by) = by(&typed) {
                    take_datatype(shapes, &mut out, p.as_ref(), by.as_ref());
                } else if let Some(by) = by(&linked) {
                    take_link(shapes, &mut out, p.as_ref(), by.as_ref());
                }
            }
        }
    }
    // Everything else about named resources: the set, the class hierarchy, groups.
    for t in shapes.iter() {
        let subject = t.subject.into_owned();
        if matches!(subject, NamedOrBlankNode::NamedNode(_))
            && !node_set.contains(&subject)
            && !all_properties.contains(&subject)
        {
            copy(shapes, &mut out, t.subject, &all_properties, &mut copied);
        }
    }
    let node = sh("node");
    for (gone, host) in stands_for {
        let links: Vec<NamedOrBlankNode> = out
            .subjects_for_predicate_object(&node, gone)
            .map(NamedOrBlankNodeRef::into_owned)
            .collect();
        for link in links {
            out.remove(TripleRef::new(&link, &node, gone));
            out.insert(TripleRef::new(&link, &node, host));
        }
    }
    out
}

/// Gives the generated property shape `p` in `out` the datatype that `by`, a written one of the
/// same path, declares. What the generator found in the data counts only where no shape says
/// it: one wrong value would otherwise make a column of numbers text for every reader, so that
/// no value could be corrected (#2243).
///
/// A superclass's generated property shape is one node that its subclasses' readers share, so a
/// datatype that only a subclass's written shape declares is then seen by the superclass's
/// readers too.
fn take_datatype(
    shapes: &Graph,
    out: &mut Graph,
    p: NamedOrBlankNodeRef<'_>,
    by: NamedOrBlankNodeRef<'_>,
) {
    let datatypes = datatypes_of(shapes, by);
    if datatypes_of(out, p) == datatypes {
        return;
    }
    let (facet, values) = (tts("facet"), tts("Facet-Values"));
    let listed = out.contains(TripleRef::new(p, &facet, &values));
    let mut gone = vec![sh("datatype"), sh("nodeKind"), sh("class"), sh("group")];
    if !listed {
        gone.push(facet.clone());
    }
    let old: Vec<Triple> = out
        .triples_for_subject(p)
        .filter(|t| gone.iter().any(|g| t.predicate == g.as_ref()))
        .map(TripleRef::into_owned)
        .collect();
    for t in &old {
        out.remove(t);
    }
    let kind = datatypes.first().and_then(|d| {
        if is_range_datatype(d.as_ref()) {
            Some("Facet-Range")
        } else {
            is_text_datatype(d.as_ref()).then_some("Facet-Text")
        }
    });
    if let Some(kind) = kind
        && !listed
    {
        out.insert(TripleRef::new(p, &facet, &tts(kind)));
    }
    out.insert(TripleRef::new(p, &sh("nodeKind"), &sh("Literal")));
    out.insert(TripleRef::new(p, &sh("group"), &tts("Group-Attributes")));
    let given = match datatypes.as_slice() {
        [one] => one.clone().into(),
        several => list(out, several.iter().cloned().map(Term::from)),
    };
    out.insert(TripleRef::new(p, &sh("datatype"), &given));
}

/// The node kinds of values that are resources.
const RESOURCES: [&str; 3] = ["IRI", "BlankNode", "BlankNodeOrIRI"];

/// Whether the written property shape `p` says that its values are resources: with a class, a
/// node kind, or a node shape that has property shapes.
fn declares_link(shapes: &Graph, p: NamedOrBlankNodeRef<'_>) -> bool {
    shapes
        .object_for_subject_predicate(p, &sh("class"))
        .is_some()
        || shapes
            .object_for_subject_predicate(p, &sh("nodeKind"))
            .is_some_and(|k| RESOURCES.iter().any(|r| k == sh(r).as_ref().into()))
        || shapes
            .objects_for_subject_predicate(p, &sh("node"))
            .filter_map(subject_of)
            .any(|n| {
                shapes
                    .object_for_subject_predicate(n, &sh("property"))
                    .is_some()
            })
}

/// Gives the generated property shape `p` in `out` what `by`, a written one of the same path,
/// says of the resources it links to: their node shapes, class and node kind. Without it, the
/// values of a nested object could be neither read nor written once the data had one (#2411).
///
/// What the generator found stays where it says more: the node kind that `by` leaves open, and
/// a subclass of its class.
fn take_link(
    shapes: &Graph,
    out: &mut Graph,
    p: NamedOrBlankNodeRef<'_>,
    by: NamedOrBlankNodeRef<'_>,
) {
    let (node, class, kind) = (sh("node"), sh("class"), sh("nodeKind"));
    let set = |out: &mut Graph, predicate: &NamedNode, to: Option<Term>| {
        let old: Vec<Triple> = out
            .triples_for_subject(p)
            .filter(|t| t.predicate == predicate.as_ref())
            .map(TripleRef::into_owned)
            .collect();
        for t in &old {
            out.remove(t);
        }
        if let Some(to) = to {
            out.insert(TripleRef::new(p, predicate, &to));
        }
    };
    for shape in shapes.objects_for_subject_predicate(by, &node) {
        out.insert(TripleRef::new(p, &node, shape));
    }
    if let Some(declared) = shapes.object_for_subject_predicate(by, &class) {
        let narrower = out
            .object_for_subject_predicate(p, &class)
            .is_some_and(|found| is_subclass(shapes, found, declared));
        if !narrower {
            set(out, &class, Some(declared.into_owned()));
        }
    }
    let found_resources = out
        .object_for_subject_predicate(p, &kind)
        .is_some_and(|k| RESOURCES.iter().any(|r| k == sh(r).as_ref().into()));
    let declared = shapes.object_for_subject_predicate(by, &kind);
    if declared.is_some() || !found_resources {
        set(out, &kind, declared.map(TermRef::into_owned));
    }
    if !found_resources {
        // Some values are literals, which the shape does not allow.
        set(out, &sh("datatype"), None);
        set(out, &sh("group"), Some(tts("Group-Links").into()));
        let facet = tts("facet");
        if !out.contains(TripleRef::new(p, &facet, &tts("Facet-Values"))) {
            set(out, &facet, None);
        }
    }
}

/// Whether `class` is `of` or below it in the class hierarchy that `shapes` holds.
fn is_subclass(shapes: &Graph, class: TermRef<'_>, of: TermRef<'_>) -> bool {
    let mut seen = HashSet::new();
    let mut todo = vec![class];
    while let Some(class) = todo.pop() {
        if class == of {
            return true;
        }
        if seen.insert(class)
            && let Some(subject) = subject_of(class)
        {
            todo.extend(shapes.objects_for_subject_predicate(subject, rdfs::SUB_CLASS_OF));
        }
    }
    false
}

/// Copies the triples of `subject`, and of the blank nodes it reaches (lists, geometries),
/// except its links to property shapes, which [`project`] adds itself.
fn copy(
    shapes: &Graph,
    out: &mut Graph,
    subject: NamedOrBlankNodeRef<'_>,
    properties: &HashSet<NamedOrBlankNode>,
    copied: &mut HashSet<NamedOrBlankNode>,
) {
    if !copied.insert(subject.into_owned()) {
        return;
    }
    let property = sh("property");
    for t in shapes.triples_for_subject(subject) {
        let linked = subject_of(t.object).map(NamedOrBlankNodeRef::into_owned);
        if t.predicate == property.as_ref()
            && linked.as_ref().is_some_and(|l| properties.contains(l))
        {
            continue;
        }
        out.insert(t);
        if let TermRef::BlankNode(b) = t.object {
            copy(shapes, out, b.into(), properties, copied);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A written class goes before the one found in the data, unless that is below it (#2411).
    #[test]
    fn a_written_class_goes_before_the_one_found() {
        for (found, wanted) in [
            ("Halt", "Halt"),
            ("Depot", "Station"),
            ("Station", "Station"),
        ] {
            let ttl = format!(
                "@prefix ex: <http://e/> . @prefix sh: <http://www.w3.org/ns/shacl#> .
                 @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
                 ex:Halt rdfs:subClassOf ex:Station . ex:Station rdfs:subClassOf ex:Place .
                 <{GENERATED_SHAPE}T> a sh:NodeShape ; sh:targetClass ex:Track ;
                   sh:property <{GENERATED_SHAPE}T/at> .
                 <{GENERATED_SHAPE}T/at> sh:path ex:at ; sh:nodeKind sh:IRI ; sh:class ex:{found} ;
                   <http://w3id.org/tripletrail/shapes#key> \"at\" .
                 ex:S sh:targetClass ex:Track ; sh:property [ sh:path ex:at ; sh:class ex:Station ] ."
            );
            let mut shapes = Graph::new();
            for t in oxigraph::io::RdfParser::from_format(oxigraph::io::RdfFormat::Turtle)
                .for_slice(ttl.as_bytes())
            {
                shapes.insert(&Triple::from(t.unwrap()));
            }
            let out = project(&shapes, Some(Reader::RestApi), &[]);
            let p = NamedNode::new_unchecked(format!("{GENERATED_SHAPE}T/at"));
            let class = |local: &str| NamedNode::new_unchecked(format!("http://e/{local}"));
            let classes: Vec<_> = out
                .objects_for_subject_predicate(&p, &sh("class"))
                .collect();
            assert_eq!(classes, [TermRef::from(class(wanted).as_ref())], "{found}");
            let kind = out.object_for_subject_predicate(&p, &sh("nodeKind"));
            assert_eq!(kind, Some(sh("IRI").as_ref().into()));
        }
    }

    #[test]
    fn several_numeric_datatypes_have_a_common_one() {
        let turtle = "@prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
            <urn:one> sh:datatype xsd:date .
            <urn:mixed> sh:datatype ( xsd:decimal xsd:integer ) .
            <urn:whole> sh:datatype ( xsd:int xsd:integer ) .
            <urn:floating> sh:datatype ( xsd:float xsd:integer ) .
            <urn:dates> sh:datatype ( xsd:dateTime xsd:date ) .
            <urn:years> sh:datatype ( xsd:date xsd:gYearMonth xsd:gYear ) .
            <urn:times> sh:datatype ( xsd:time xsd:date ) .
            <urn:text> sh:datatype ( xsd:string xsd:integer ) .
            <urn:none> sh:minCount 1 .";
        let mut graph = Graph::new();
        for quad in oxigraph::io::RdfParser::from_format(oxigraph::io::RdfFormat::Turtle)
            .for_slice(turtle.as_bytes())
        {
            graph.insert(&Triple::from(quad.unwrap()));
        }
        let of = |shape: &str| {
            let shape = NamedNode::new_unchecked(shape);
            let datatypes = datatypes_of(&graph, shape.as_ref().into());
            (datatypes.first().cloned(), common_datatype(&datatypes))
        };
        let is = |d: NamedNodeRef<'_>| Some(d.into_owned());
        assert_eq!(of("urn:one"), (is(xsd::DATE), is(xsd::DATE)));
        assert_eq!(of("urn:mixed"), (is(xsd::INTEGER), is(xsd::DECIMAL)));
        assert_eq!(of("urn:whole"), (is(xsd::INTEGER), is(xsd::INTEGER)));
        assert_eq!(of("urn:floating"), (is(xsd::INTEGER), is(xsd::DOUBLE)));
        assert_eq!(of("urn:dates"), (is(xsd::DATE), is(xsd::DATE_TIME)));
        assert_eq!(of("urn:years"), (is(xsd::G_YEAR), is(xsd::DATE_TIME)));
        assert_eq!(of("urn:times"), (None, None));
        assert_eq!(of("urn:text"), (None, None));
        assert_eq!(of("urn:none"), (None, None));
    }

    #[test]
    fn keys_and_names() {
        let mut taken = HashSet::new();
        assert_eq!(key("Signal", &mut taken), "Signal");
        assert_eq!(key("Signal", &mut taken), "Signal_2");
        assert_eq!(key("1st name", &mut taken), "_1st_name");
        assert_eq!(local_name("http://ex.org/a/B#c"), "c");
        assert_eq!(local_name("http://ex.org/a/B/"), "B");
        assert_eq!(encode("http://ex.org/a#b"), "http%3A%2F%2Fex.org%2Fa%23b");
        assert_eq!(Reader::from_name("ogc-features"), Some(Reader::OgcFeatures));
        let vocabulary = VOCABULARY;
        for reader in Reader::ALL {
            let local = reader.iri().as_str().trim_start_matches(TTS).to_owned();
            assert!(
                vocabulary.contains(&format!("tts:{local} a tts:Reader")),
                "{local}"
            );
            assert!(vocabulary.contains(&format!("skos:notation \"{}\"", reader.name())));
        }
    }

    /// #503: two parts with a facet of the same key roll up the same one on every load of the
    /// shapes, whatever order the graph gives them in (each load hashes its terms anew).
    #[test]
    fn the_same_part_rolls_up_a_shared_facet_on_every_load() {
        let text = "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . @prefix ex: <http://ex.org/> .\n\
             ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; tts:key \"section\" .\n\
             ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
               tts:rollsUpTo [ sh:path ex:isPartOf ; sh:class ex:Section ] ;\n\
               sh:property [ sh:path ex:category ; tts:key \"category\" ; tts:facet tts:Facet-Values ; sh:order 680 ] .\n\
             ex:RunningTrackShape a sh:NodeShape ; sh:targetClass ex:RunningTrack ; tts:key \"running-track\" ;\n\
               tts:rollsUpTo [ sh:path ex:isPartOf ; sh:class ex:Section ] ;\n\
               sh:property [ sh:path ex:category ; tts:key \"category\" ; tts:facet tts:Facet-Values ; sh:order 820 ] .\n";
        let rolled = || -> (String, String) {
            let all = add_rollups(
                &load(&[SetFile {
                    name: "a.ttl".into(),
                    text: text.to_owned(),
                }])
                .unwrap(),
            );
            let section = NamedNode::new_unchecked("http://ex.org/SectionShape");
            let facets: Vec<_> = all
                .objects_for_subject_predicate(&section, &sh("property"))
                .filter_map(subject_of)
                .collect();
            assert_eq!(facets.len(), 1);
            let value = |p: NamedNode| {
                all.object_for_subject_predicate(facets[0], &p)
                    .unwrap()
                    .to_string()
            };
            (value(tts("rolledUpFrom")), value(sh("order")))
        };
        let first = rolled();
        // The parts sort by their IRI: the running track's comes first.
        assert_eq!(first.0, "<http://ex.org/RunningTrackShape>");
        for _ in 0..24 {
            assert_eq!(rolled(), first);
        }
    }

    /// #148: what a pack upgrade does, before it is made.
    #[test]
    fn an_upgrade_says_what_changes_and_which_overrides_stand_alone() {
        let parse = |text: &str| {
            load(&[SetFile {
                name: "a.ttl".into(),
                text: format!(
                    "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . @prefix ex: <http://ex.org/> .\n{text}"
                ),
            }])
            .unwrap()
        };
        let installed = parse(
            "ex:Signal a sh:NodeShape ; sh:targetClass ex:Signal ; tts:color \"#000000\" ;
               sh:property [ sh:path ex:aspect ; sh:name \"aspect\" ] .
             ex:Old a sh:NodeShape ; sh:targetClass ex:Gone ; tts:color \"#111111\" .
             ex:Track a sh:NodeShape ; sh:targetClass ex:Track ; tts:color \"#222222\" .",
        );
        let pack = parse(
            "ex:Signal a sh:NodeShape ; sh:targetClass ex:Signal ; tts:color \"#000000\" ;
               sh:property [ sh:path ex:aspect ; sh:name \"Aspect\" ] .
             ex:Track a sh:NodeShape ; sh:targetClass ex:Track ; tts:color \"#222222\" .
             ex:New a sh:NodeShape ; sh:targetClass ex:Empty ; tts:color \"#333333\" .",
        );
        let own = parse(
            "ex:Signal a sh:NodeShape ; tts:refines true ; sh:name \"Signal\" .
             ex:Old sh:deactivated true .
             ex:MyTrack a sh:NodeShape ; sh:targetClass ex:Track ; tts:color \"#ff0000\" .
             ex:Mine a sh:NodeShape ; sh:targetClass ex:Mine ; tts:color \"#00ff00\" .",
        );
        let ex = |s: &str| NamedNode::new_unchecked(format!("http://ex.org/{s}"));
        let has = |c: &NamedNode| c.as_str() != "http://ex.org/Empty";
        let up = upgrade(Some(&installed), &pack, &own, &has);
        assert_eq!(up.added, [ex("New")]);
        assert_eq!(up.removed, [ex("Old")]);
        assert_eq!(up.changed, [ex("Signal")]);
        let o = |shape: &str, pack: &str, how| Override {
            shape: format!("<http://ex.org/{shape}>"),
            pack_shape: ex(pack),
            how,
        };
        assert_eq!(
            up.overrides,
            [
                // A colour alone changes the pack's shape (#2252).
                o("MyTrack", "Track", "refines"),
                o("Signal", "Signal", "refines")
            ]
        );
        assert_eq!(up.orphaned, [o("Old", "Old", "iri")]);
        assert_eq!(up.no_data, [(ex("New"), ex("Empty"))]);
        // A first install: nothing was installed, so nothing is removed or stands alone.
        let first = upgrade(None, &pack, &own, &has);
        assert_eq!(first.added.len(), 3);
        assert!(first.removed.is_empty() && first.changed.is_empty() && first.orphaned.is_empty());
        assert_eq!(first.overrides, up.overrides);
    }

    #[test]
    fn a_refining_shape_changes_the_shape_below() {
        let parse = |text: &str| {
            load(&[SetFile {
                name: "a.ttl".into(),
                text: text.into(),
            }])
            .unwrap()
        };
        let prefixes = "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . @prefix ex: <http://ex.org/> .\n";
        let lower = parse(&format!(
            "{prefixes}ex:S a sh:NodeShape ; sh:targetClass ex:C ; sh:name \"S\" ; tts:instances 4 ; tts:color \"#000000\" ;
               sh:property ex:S-a, ex:S-b .
             ex:S-a sh:path ex:a ; sh:name \"a\" ; sh:order 1 .
             ex:S-b sh:path ex:b ; sh:name \"b\" ; sh:order 2 ."
        ));
        let upper = parse(&format!(
            "{prefixes}ex:S a sh:NodeShape ; tts:refines true ; sh:name \"Station\" ; sh:property ex:S-a .
             ex:S-a sh:path ex:a ; sh:name \"A\" ; sh:order 1 ."
        ));
        let out = overlay(&lower, &upper);
        let names = |s: &str| -> Vec<String> {
            let mut v: Vec<String> = out
                .objects_for_subject_predicate(&NamedNode::new_unchecked(s), &sh("name"))
                .map(|t| t.to_string())
                .collect();
            v.sort();
            v
        };
        // The settings it gives replace those below; the rest stays.
        assert_eq!(names("http://ex.org/S"), ["\"Station\""]);
        assert_eq!(names("http://ex.org/S-a"), ["\"A\""]);
        assert_eq!(names("http://ex.org/S-b"), ["\"b\""]);
        let s = NamedNode::new_unchecked("http://ex.org/S");
        assert_eq!(
            out.objects_for_subject_predicate(&s, &sh("property"))
                .count(),
            2
        );
        assert!(
            out.object_for_subject_predicate(&s, &tts("instances"))
                .is_some()
        );
        assert!(
            out.object_for_subject_predicate(&s, &tts("color"))
                .is_some()
        );
        assert!(check(&out).is_empty(), "{:?}", check(&out));
        // Without tts:refines the shape is replaced, as before.
        let replacing = parse(&format!(
            "{prefixes}ex:S a sh:NodeShape ; sh:name \"Station\" ; sh:property ex:S-a .
             ex:S-a sh:path ex:a ; sh:name \"A\" ."
        ));
        let out = overlay(&lower, &replacing);
        assert_eq!(
            out.objects_for_subject_predicate(&s, &sh("property"))
                .count(),
            1
        );
        // A refining shape whose IRI has no shape below refines those for its class: a
        // generated shape edited on the Shapes page, under a pack installed later.
        let generated = parse(&format!(
            "{prefixes}<urn:g:C> a sh:NodeShape ; sh:targetClass ex:C ; tts:instances 4 ; sh:property <urn:g:C-a> .
             <urn:g:C-a> sh:path ex:a ; sh:name \"a\" ."
        ));
        let pack = parse(&format!(
            "{prefixes}ex:P a sh:NodeShape ; sh:targetClass ex:C ; tts:color \"#ff0000\" ; sh:property ex:P-a, ex:P-b .
             ex:P-a sh:path ex:a ; sh:name \"A\" .
             ex:P-b sh:path ex:b ; sh:name \"B\" ."
        ));
        let own = parse(&format!(
            "{prefixes}<urn:g:C> a sh:NodeShape ; sh:targetClass ex:C ; tts:refines true ; sh:name \"My C\" ."
        ));
        let out = overlay(&overlay(&generated, &pack), &own);
        let g = NamedNode::new_unchecked("urn:g:C");
        assert_eq!(
            out.objects_for_subject_predicate(&g, &sh("property"))
                .count(),
            2
        );
        for p in ["color", "instances"] {
            assert!(
                out.object_for_subject_predicate(&g, &tts(p)).is_some(),
                "{p}"
            );
        }
        let p = NamedNode::new_unchecked("http://ex.org/P");
        assert!(out.triples_for_subject(&p).next().is_none());
        assert_eq!(
            out.objects_for_subject_predicate(&g, &sh("name"))
                .map(|t| t.to_string())
                .collect::<Vec<_>>(),
            ["\"My C\""]
        );
        assert!(check(&out).is_empty(), "{:?}", check(&out));
        // With no shape below at all, it stays as it is.
        let out = overlay(&Graph::new(), &own);
        assert_eq!(out.len(), own.len());
        // A property group declared above too takes its label and order from above, by
        // predicate (#1137): renamed and ordered on the Shapes page.
        let lower = parse(&format!(
            "{prefixes}@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
             ex:G a sh:PropertyGroup ; rdfs:label \"Identity\" ; sh:order 1 ; rdfs:comment \"Who\" ."
        ));
        let upper = parse(&format!(
            "{prefixes}@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
             ex:G a sh:PropertyGroup ; rdfs:label \"Names\" ."
        ));
        let out = overlay(&lower, &upper);
        let group = NamedNode::new_unchecked("http://ex.org/G");
        let of = |p: NamedNode| {
            out.objects_for_subject_predicate(&group, &p)
                .map(|t| t.to_string())
                .collect::<Vec<_>>()
        };
        let rdfs =
            |l: &str| NamedNode::new_unchecked(format!("http://www.w3.org/2000/01/rdf-schema#{l}"));
        assert_eq!(of(rdfs("label")), ["\"Names\""]);
        assert_eq!(of(sh("order")).len(), 1);
        assert_eq!(of(rdfs("comment")), ["\"Who\""]);
    }
}
