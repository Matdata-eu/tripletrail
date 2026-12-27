//! Shapes read from a shapes graph into a compact form: paths parsed, lists read, patterns
//! compiled and shapes referring to each other by index.

use crate::ShaclError;
use crate::graph::{DataGraph, subject};
use crate::path::{Path, list};
use crate::recursion::{self, Links};
use crate::rules::{NodeExpr, Rule, RuleKind};
use crate::sparql::{self, ShapeQuery, var};
use crate::value::number;
use crate::vocab::{rdf, rdfs, sh, tts};
use oxigraph::model::{NamedNode, NamedNodeRef, Term};
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use spargebra::Query;
use spargebra::algebra::GraphPattern;
use std::collections::BTreeSet;
use std::rc::Rc;

/// A shape's index in its [`Shapes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShapeId(pub(crate) u32);

/// A node or property shape.
#[derive(Debug)]
pub struct Shape {
    /// The shape's node in the shapes graph.
    pub node: Term,
    pub(crate) path: Option<Path>,
    pub(crate) targets: Vec<Target>,
    pub(crate) components: Vec<Component>,
    pub(crate) deactivated: bool,
    /// `sh:severity` (`sh:Violation` when absent).
    pub(crate) severity: Term,
    /// The severity of each of `components` given on its own triple, as an RDF 1.2
    /// annotation (`sh:datatype xsd:integer {| sh:severity sh:Warning |}`), else `None`.
    pub(crate) severities: Vec<Option<Term>>,
    /// `sh:message`s, used for every result of the shape.
    pub(crate) messages: Vec<Term>,
    /// The constant value nodes `sh:values` adds to a property shape's value nodes.
    pub(crate) values: Vec<Term>,
    /// The constant `sh:defaultValue` of a property shape: its value node when it has no other.
    pub(crate) default_value: Option<Term>,
    /// The shape's IRI, or for a blank node shape a stable IRI named for it (see
    /// [`Shape::iri`]).
    pub(crate) iri: NamedNode,
}

impl Shape {
    /// The path of a property shape.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_ref()
    }

    /// Whether the shape has targets.
    pub fn has_targets(&self) -> bool {
        !self.targets.is_empty()
    }

    /// The shape's IRI. A blank node shape (a property shape written inline, say) has a new
    /// label in every read of the shapes graph, so it gets an IRI that is the same in every
    /// run while the shape says the same thing: its nearest ancestor with an IRI (the node
    /// shape it belongs to), then `#` (`-` when that IRI has a `#`) and 16 hexadecimal digits
    /// of a 64-bit FNV-1a hash of the shape's triples written out, nested blank nodes and
    /// lists in full and sorted. With no ancestor with an IRI it is
    /// `urn:x-tripletrail-shacl:shape:` and the digits. Two blank node shapes of one ancestor
    /// that say exactly the same thing share it.
    pub fn iri(&self) -> &NamedNode {
        &self.iri
    }
}

#[derive(Debug)]
pub(crate) enum Target {
    Node(Term),
    Class(Term),
    SubjectsOf(NamedNode),
    ObjectsOf(NamedNode),
    /// A SPARQL-based target (an index in [`Shapes::target_queries`]): the `?this` of its
    /// solutions.
    Sparql(u32),
    /// `sh:targetWhere` (SHACL 1.2): the nodes of the data graph that conform to this shape.
    Where(ShapeId),
}

/// A SPARQL-based constraint, or a constraint of a SPARQL-based constraint component.
#[derive(Debug)]
pub(crate) struct SparqlCheck {
    /// The shape it belongs to (whose path gives the value nodes of an ASK validator).
    pub shape: ShapeId,
    /// A SELECT query (solutions are violations); for an ASK validator, the ASK pattern as
    /// `SELECT DISTINCT $this $value` (the value nodes that conform).
    pub query: ShapeQuery,
    /// An ASK validator, checked per value node with `$value` bound.
    pub ask: bool,
    /// `$value` is bound to the focus node (SELECT validators of node shapes).
    pub bind_value: bool,
    /// `$this` is projected, so one query can check many focus nodes.
    pub batch: bool,
    /// The `OFFSET` and `LIMIT` of a query that checks many focus nodes, taken off it: each
    /// focus node skips and keeps that many of its own solutions, as if it ran alone (#1860).
    pub slice: Option<(usize, Option<usize>)>,
    /// Runs once over the whole data graph, unbound, when there are more focus nodes than
    /// one batch, and its solutions are kept for the focus nodes among them: for built-in
    /// checks whose query reads every subject anyway (`tt:hasPeriod` reads the periods of all
    /// entities at once), which per batch would make validation quadratic.
    pub whole: bool,
    /// A built-in check that runs on the evaluator's own store when it has one and the data
    /// graph is that store's ([`crate::Evaluator::select_check`], #1032): its query engine
    /// reads `tt:hasPeriod` on ids, and only the focus nodes' periods.
    pub on_store: bool,
    /// For the interval check of `tts:orderedPeriod`, its path as SPARQL: the evaluator may
    /// give its solutions itself ([`crate::Evaluator::ordered_period`], #1032).
    pub ordered_period: Option<String>,
    /// The constraint component it checks: `sh:SPARQLConstraintComponent` or the SPARQL-based
    /// constraint component's node.
    pub source: Term,
    /// The `sh:message`s of the SPARQL-based constraint or validator.
    pub messages: Vec<Term>,
    /// The `sh:sparql` node of a SPARQL-based constraint (`sh:sourceConstraint`).
    pub constraint: Option<Term>,
}

/// The variables bound before a constraint's query runs.
fn bound_variables(
    constants: &[(spargebra::term::Variable, Term)],
) -> Vec<spargebra::term::Variable> {
    let constants = constants.iter().map(|(v, _)| v.clone());
    constants.chain([var("this"), var("value")]).collect()
}

pub(crate) const KIND_IRI: u8 = 1;
pub(crate) const KIND_BLANK: u8 = 2;
pub(crate) const KIND_LITERAL: u8 = 4;
/// `sh:TripleTerm` (SHACL 1.2).
pub(crate) const KIND_TRIPLE: u8 = 8;

#[derive(Debug)]
pub(crate) enum Component {
    MinCount(usize),
    MaxCount(usize),
    HasValue(Term),
    In(FxHashSet<Term>),
    /// The node kinds allowed (bits; a SHACL 1.2 list of kinds is their union).
    NodeKind(u8),
    /// The datatypes allowed: one, or any of a SHACL 1.2 list.
    Datatype(Vec<NamedNode>),
    MinExclusive(Term),
    MinInclusive(Term),
    MaxExclusive(Term),
    MaxInclusive(Term),
    MinLength(usize),
    MaxLength(usize),
    Pattern(Regex),
    LanguageIn(Vec<String>),
    UniqueLang,
    /// The classes of which each value is an instance: one, or any of a SHACL 1.2 list.
    Class(Vec<Term>),
    /// `sh:equals`, `sh:disjoint`, `sh:lessThan`, `sh:lessThanOrEquals`: compare the values
    /// with those of another path from the focus node (a property, or in SHACL 1.2 any path).
    Equals(Path),
    Disjoint(Path),
    LessThan(Path),
    LessThanOrEquals(Path),
    /// `sh:subsetOf` (SHACL 1.2): each value is also a value of the path from the focus node.
    SubsetOf(Path),
    Closed {
        allowed: FxHashSet<NamedNode>,
        /// `sh:closed sh:ByTypes` (SHACL 1.2): the properties each type of the focus node
        /// allows besides `allowed` and `rdf:type` (see [`Compiler::properties_by_type`]).
        by_types: Option<std::sync::Arc<FxHashMap<Term, FxHashSet<NamedNode>>>>,
    },
    Not(ShapeId),
    And(Vec<ShapeId>),
    Or(Vec<ShapeId>),
    Xone(Vec<ShapeId>),
    Node(ShapeId),
    Property(ShapeId),
    Qualified {
        shape: ShapeId,
        min: Option<usize>,
        max: Option<usize>,
        disjoint: bool,
        /// The qualified value shapes of the sibling property shapes (when `disjoint`).
        siblings: Vec<ShapeId>,
    },
    /// A SHACL-SPARQL constraint (an index in [`Shapes::checks`]).
    Sparql(u32),
    /// `sh:memberShape` (SHACL 1.2): each value is a well-formed list whose members conform.
    MemberShape(ShapeId),
    /// `sh:minListLength` (SHACL 1.2): each value is a well-formed list with at least n members.
    MinListLength(usize),
    /// `sh:maxListLength` (SHACL 1.2): each value is a well-formed list with at most n members.
    MaxListLength(usize),
    /// `sh:uniqueMembers true` (SHACL 1.2): each value is a well-formed list without repeats.
    UniqueMembers,
    /// `sh:rootClass` (SHACL 1.2): each value is an IRI that is one of the classes or a SHACL
    /// subclass of one.
    RootClass(Vec<Term>),
    /// `sh:singleLine true` (SHACL 1.2): no value is a literal with a line break.
    SingleLine,
    /// `sh:someValue` (SHACL 1.2): at least one value conforms to the shape.
    SomeValue(ShapeId),
    /// `sh:uniqueValuesFor` (SHACL 1.2): no other target node of `shape` (the shape that holds
    /// it) has exactly the same values of `properties` as a value.
    UniqueValuesFor {
        shape: ShapeId,
        properties: Vec<NamedNode>,
    },
    /// `sh:reifierShape` (SHACL 1.2) on a property shape with `path`: every reifier of the
    /// triple from the focus node to a value (`?r rdf:reifies <<( focus p value )>>`)
    /// conforms to `shape`; with `sh:reificationRequired true` there is at least one.
    ReifierShape {
        shape: ShapeId,
        required: bool,
        path: Path,
    },
}

impl Component {
    /// Rough cost, to check cheap components first.
    fn cost(&self) -> u8 {
        match self {
            Self::MinCount(_) | Self::MaxCount(_) | Self::HasValue(_) | Self::In(_) => 0,
            Self::NodeKind(_)
            | Self::Datatype(_)
            | Self::MinExclusive(_)
            | Self::MinInclusive(_)
            | Self::MaxExclusive(_)
            | Self::MaxInclusive(_)
            | Self::MinLength(_)
            | Self::MaxLength(_)
            | Self::LanguageIn(_)
            | Self::UniqueLang
            | Self::MinListLength(_)
            | Self::MaxListLength(_)
            | Self::UniqueMembers
            | Self::SingleLine => 1,
            Self::Pattern(_) => 2,
            Self::Class(_)
            | Self::Equals(_)
            | Self::Disjoint(_)
            | Self::LessThan(_)
            | Self::LessThanOrEquals(_)
            | Self::SubsetOf(_)
            | Self::RootClass(_)
            | Self::Closed { .. } => 3,
            Self::Sparql(_) => 5,
            _ => 4,
        }
    }
}

/// Why a shape is slow to judge ([`Shapes::slow`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slow {
    Sparql,
    Rules,
}

/// Compiled shapes.
#[derive(Debug, Default)]
pub struct Shapes {
    shapes: Vec<Shape>,
    by_node: FxHashMap<Term, ShapeId>,
    targeted: Vec<ShapeId>,
    pub(crate) checks: Vec<SparqlCheck>,
    pub(crate) target_queries: Vec<ShapeQuery>,
    pub(crate) rules: Vec<Rule>,
    /// How each shape refers to others.
    links: Vec<Links>,
}

impl Shapes {
    /// Compiles the shapes of a shapes graph: those typed `sh:NodeShape` or `sh:PropertyShape`,
    /// those with targets, and the shapes they refer to.
    pub fn compile(g: &dyn DataGraph) -> Result<Self, ShaclError> {
        Self::compile_with(g, &[])
    }

    /// As [`Shapes::compile`], also compiling the shapes at `roots` (which must have at least one
    /// triple in the shapes graph).
    pub fn compile_with(g: &dyn DataGraph, roots: &[Term]) -> Result<Self, ShaclError> {
        let mut c = Compiler {
            g,
            shapes: Self::default(),
            annotations: annotations(g),
            components: Rc::new(Vec::new()),
            by_type: None,
            left: MAX_WRITTEN,
        };
        c.components = Rc::new(c.components()?);
        let mut candidates = Vec::new();
        let mut pairs = Vec::new();
        g.with_predicate(rdf::TYPE, &mut pairs);
        for (s, o) in pairs.drain(..) {
            if o.as_ref() == sh::NODE_SHAPE.into()
                || o.as_ref() == sh::PROPERTY_SHAPE.into()
                || o.as_ref() == sh::SHAPE_CLASS.into()
            {
                candidates.push(s);
            }
        }
        for p in [
            sh::TARGET_NODE,
            sh::TARGET_CLASS,
            sh::TARGET_SUBJECTS_OF,
            sh::TARGET_OBJECTS_OF,
            sh::TARGET_WHERE,
            sh::TARGET,
        ] {
            g.with_predicate(p, &mut pairs);
            candidates.extend(pairs.drain(..).map(|(s, _)| s));
        }
        for r in roots {
            let mut out = Vec::new();
            g.outgoing(r, &mut out);
            if out.is_empty() {
                return Err(ShaclError::Shape(format!(
                    "no shape {r} in the shapes graph"
                )));
            }
            candidates.push(r.clone());
        }
        for node in candidates {
            c.shape(&node, 0)?;
        }
        c.finish();
        c.name_blank_shapes()?;
        c.shapes.links = recursion::links(&c.shapes.shapes);
        Ok(c.shapes)
    }

    /// The shape at `node`, if it was compiled.
    pub fn shape(&self, node: &Term) -> Option<ShapeId> {
        self.by_node.get(node).copied()
    }

    pub fn get(&self, id: ShapeId) -> &Shape {
        &self.shapes[id.0 as usize]
    }

    pub(crate) fn links(&self, id: ShapeId) -> Links {
        self.links[id.0 as usize]
    }

    pub fn len(&self) -> usize {
        self.shapes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// The shapes with targets.
    pub fn targeted(&self) -> &[ShapeId] {
        &self.targeted
    }

    /// Whether some shape has SHACL-AF rules (`sh:rule`).
    pub fn has_rules(&self) -> bool {
        !self.rules.is_empty()
    }

    /// Whether validation runs SPARQL queries (SPARQL-based constraints, constraint components
    /// or targets).
    pub fn uses_sparql(&self) -> bool {
        !self.checks.is_empty() || !self.target_queries.is_empty()
    }

    /// The shapes whose checks can cost far more than reading the nodes a write changes, each
    /// with why: a SPARQL query (a constraint, a constraint component or a target), judged on
    /// all its targets, or rules, which run on all the data.
    pub fn slow(&self) -> Vec<(&NamedNode, Slow)> {
        let mut out: Vec<(&NamedNode, Slow)> = Vec::new();
        let sparql = self.checks.iter().map(|c| c.shape).chain(
            (0..self.shapes.len() as u32).map(ShapeId).filter(|&s| {
                let is_query = |t: &Target| matches!(t, Target::Sparql(_));
                self.get(s).targets.iter().any(is_query)
            }),
        );
        for shape in sparql {
            out.push((self.get(shape).iri(), Slow::Sparql));
        }
        for rule in &self.rules {
            out.push((self.get(rule.shape).iri(), Slow::Rules));
        }
        out.sort_by(|a, b| (a.0.as_str(), a.1).cmp(&(b.0.as_str(), b.1)));
        out.dedup();
        out
    }

    /// The predicates validation reads in the data graph (always `sh:shape`), or `None` when
    /// it may read any (a closed shape, `sh:targetWhere`, SPARQL queries, or rules).
    pub fn reads(&self) -> Option<BTreeSet<String>> {
        if self.uses_sparql() || self.has_rules() {
            return None;
        }
        // A node of the data graph that names a shape with `sh:shape` is a focus node of it.
        let mut out = BTreeSet::from([sh::SHAPE.as_str().to_owned()]);
        let mut classes = false;
        for s in &self.shapes {
            if let Some(p) = &s.path {
                p.predicates(&mut out);
            }
            for t in &s.targets {
                match t {
                    Target::Node(_) | Target::Sparql(_) => {}
                    // Any node of the data graph may be one.
                    Target::Where(_) => return None,
                    Target::Class(_) => classes = true,
                    Target::SubjectsOf(p) | Target::ObjectsOf(p) => {
                        out.insert(p.as_str().to_owned());
                    }
                }
            }
            for c in &s.components {
                match c {
                    Component::Class(_) | Component::RootClass(_) => classes = true,
                    Component::UniqueValuesFor { properties, .. } => {
                        out.extend(properties.iter().map(|p| p.as_str().to_owned()));
                    }
                    Component::Equals(p)
                    | Component::Disjoint(p)
                    | Component::LessThan(p)
                    | Component::LessThanOrEquals(p)
                    | Component::SubsetOf(p) => p.predicates(&mut out),
                    Component::Closed { .. } => return None,
                    _ => {}
                }
            }
        }
        if classes {
            out.insert(rdf::TYPE.as_str().to_owned());
            out.insert(rdfs::SUB_CLASS_OF.as_str().to_owned());
        }
        Some(out)
    }
}

struct Compiler<'a> {
    g: &'a dyn DataGraph,
    shapes: Shapes,
    /// The annotations of the shapes graph's triples (SHACL 1.2): `sh:deactivated` and
    /// `sh:severity` on a reifier of a constraint's triple.
    annotations: FxHashMap<(Term, NamedNode, Term), Annotation>,
    /// The SPARQL-based constraint components of the shapes graph.
    components: Rc<Vec<ComponentDef>>,
    /// [`Compiler::properties_by_type`], once a shape needs it.
    by_type: Option<std::sync::Arc<FxHashMap<Term, FxHashSet<NamedNode>>>>,
    /// How many more parts of node expressions and blank node shapes may be written out:
    /// shapes that share blank nodes repeat them ([`MAX_WRITTEN`]).
    left: usize,
}

/// See [`Compiler::left`]: far more than any shapes graph has.
const MAX_WRITTEN: usize = if cfg!(test) { 100_000 } else { 1_000_000 };

/// Takes one from `left`.
fn take(left: &mut usize) -> Result<(), ShaclError> {
    *left = left.checked_sub(1).ok_or_else(|| {
        bad(format!(
            "the shapes have more than {MAX_WRITTEN} parts, counting a shared one each time it \
             is used"
        ))
    })?;
    Ok(())
}

/// What a reifier of a shapes graph triple says of that one constraint.
#[derive(Default)]
struct Annotation {
    deactivated: bool,
    severity: Option<Term>,
}

/// A SPARQL-based constraint component (`sh:ConstraintComponent`).
struct ComponentDef {
    node: Term,
    params: Vec<Param>,
    validator: Option<ValidatorDef>,
    node_validator: Option<ValidatorDef>,
    property_validator: Option<ValidatorDef>,
}

/// A parameter of a constraint component or target type.
#[derive(Clone)]
struct Param {
    path: NamedNode,
    /// The variable it binds: the local name of its path.
    name: String,
    optional: bool,
}

/// An ASK or SELECT validator.
struct ValidatorDef {
    node: Term,
    text: String,
    ask: bool,
    prefixes: Vec<(String, String)>,
}

/// The local name of an IRI (after its last `#`, `/` or `:`).
fn local_name(n: &NamedNode) -> &str {
    let s = n.as_str();
    s.rfind(['#', '/', ':']).map_or(s, |i| &s[i + 1..])
}

/// Every combination of one value per parameter (absent optional parameters unbound).
fn combinations(values: &[(Param, Vec<Term>)]) -> Vec<Vec<(String, Term)>> {
    let mut out: Vec<Vec<(String, Term)>> = vec![Vec::new()];
    for (p, vs) in values {
        if vs.is_empty() {
            continue;
        }
        let mut next = Vec::new();
        for combo in &out {
            for v in vs {
                let mut c = combo.clone();
                c.push((p.name.clone(), v.clone()));
                next.push(c);
            }
        }
        out = next;
        if out.len() > 64 {
            out.truncate(64);
        }
    }
    out
}

fn bad(msg: String) -> ShaclError {
    ShaclError::Shape(msg)
}

impl Compiler<'_> {
    /// The objects of `s p ?o`, without those whose triple is annotated `sh:deactivated true`.
    fn objects(&self, s: &Term, p: NamedNodeRef<'_>) -> Vec<Term> {
        let mut out = Vec::new();
        self.g.objects(s, p, &mut out);
        if !self.annotations.is_empty() {
            out.retain(|o| {
                !self
                    .annotations
                    .get(&(s.clone(), p.into_owned(), o.clone()))
                    .is_some_and(|a| a.deactivated)
            });
        }
        out
    }

    /// The severity annotated on the triple of `node` that gives component `c`.
    fn annotated_severity(&self, node: &Term, c: &Component) -> Option<Term> {
        if self.annotations.is_empty() {
            return None;
        }
        let p = self.parameter(c)?;
        let severity = |o: &Term| {
            self.annotations
                .get(&(node.clone(), p.into_owned(), o.clone()))
                .and_then(|a| a.severity.clone())
        };
        let by_shape = |id: &ShapeId| severity(&self.shapes.shapes[id.0 as usize].node);
        match c {
            Component::Not(id)
            | Component::Node(id)
            | Component::Property(id)
            | Component::MemberShape(id)
            | Component::SomeValue(id)
            | Component::Qualified { shape: id, .. }
            | Component::ReifierShape { shape: id, .. } => by_shape(id),
            Component::Sparql(k) if self.shapes.checks[*k as usize].constraint.is_some() => {
                severity(self.shapes.checks[*k as usize].constraint.as_ref()?)
            }
            // Otherwise when the parameter has one value: several give one component each,
            // with nothing to tell them apart by.
            _ => match self.objects(node, p).as_slice() {
                [o] => severity(o),
                _ => None,
            },
        }
    }

    /// The parameter of the shapes graph that gives component `c`, for its annotations.
    fn parameter(&self, c: &Component) -> Option<NamedNodeRef<'static>> {
        Some(match c {
            Component::MinCount(_) => sh::MIN_COUNT,
            Component::MaxCount(_) => sh::MAX_COUNT,
            Component::HasValue(_) => sh::HAS_VALUE,
            Component::In(_) => sh::IN,
            Component::NodeKind(_) => sh::NODE_KIND,
            Component::Datatype(_) => sh::DATATYPE,
            Component::MinExclusive(_) => sh::MIN_EXCLUSIVE,
            Component::MinInclusive(_) => sh::MIN_INCLUSIVE,
            Component::MaxExclusive(_) => sh::MAX_EXCLUSIVE,
            Component::MaxInclusive(_) => sh::MAX_INCLUSIVE,
            Component::MinLength(_) => sh::MIN_LENGTH,
            Component::MaxLength(_) => sh::MAX_LENGTH,
            Component::Pattern(_) => sh::PATTERN,
            Component::LanguageIn(_) => sh::LANGUAGE_IN,
            Component::UniqueLang => sh::UNIQUE_LANG,
            Component::Class(_) => sh::CLASS,
            Component::Equals(_) => sh::EQUALS,
            Component::Disjoint(_) => sh::DISJOINT,
            Component::LessThan(_) => sh::LESS_THAN,
            Component::LessThanOrEquals(_) => sh::LESS_THAN_OR_EQUALS,
            Component::SubsetOf(_) => sh::SUBSET_OF,
            Component::Closed { .. } => sh::CLOSED,
            Component::Not(_) => sh::NOT,
            Component::And(_) => sh::AND,
            Component::Or(_) => sh::OR,
            Component::Xone(_) => sh::XONE,
            Component::Node(_) => sh::NODE,
            Component::Property(_) => sh::PROPERTY,
            Component::Qualified { .. } => sh::QUALIFIED_VALUE_SHAPE,
            Component::MemberShape(_) => sh::MEMBER_SHAPE,
            Component::MinListLength(_) => sh::MIN_LIST_LENGTH,
            Component::MaxListLength(_) => sh::MAX_LIST_LENGTH,
            Component::UniqueMembers => sh::UNIQUE_MEMBERS,
            Component::RootClass(_) => sh::ROOT_CLASS,
            Component::SingleLine => sh::SINGLE_LINE,
            Component::SomeValue(_) => sh::SOME_VALUE,
            Component::UniqueValuesFor { .. } => sh::UNIQUE_VALUES_FOR,
            Component::ReifierShape { .. } => sh::REIFIER_SHAPE,
            Component::Sparql(k) => {
                let check = &self.shapes.checks[*k as usize];
                if check.source == tts::ORDERED_PERIOD_CONSTRAINT_COMPONENT.into() {
                    return Some(tts::ORDERED_PERIOD);
                }
                if check.source != sh::SPARQL_CONSTRAINT_COMPONENT.into() {
                    return None;
                }
                sh::SPARQL
            }
        })
    }

    fn integer(&self, node: &Term, p: NamedNodeRef<'_>) -> Result<Option<usize>, ShaclError> {
        match self.objects(node, p).first() {
            None => Ok(None),
            Some(Term::Literal(l)) => l
                .value()
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| bad(format!("{p} of {node} must be a non-negative integer"))),
            Some(other) => Err(bad(format!("{p} of {node} is {other}, not an integer"))),
        }
    }

    fn flag(&self, node: &Term, p: NamedNodeRef<'_>) -> bool {
        self.objects(node, p)
            .first()
            // Parameters compare as RDF terms: only `true` (not `"1"^^xsd:boolean`) is true.
            .is_some_and(|t| matches!(t, Term::Literal(l) if l.value() == "true"))
    }

    fn iri(&self, node: &Term, p: NamedNodeRef<'_>, t: Term) -> Result<NamedNode, ShaclError> {
        match t {
            Term::NamedNode(n) => Ok(n),
            other => Err(bad(format!("{p} of {node} is {other}, not an IRI"))),
        }
    }

    /// The value of a parameter that SHACL 1.2 also takes as a list (sh:datatype, sh:nodeKind,
    /// sh:class): the list's members when it is one (`rdf:nil`, or a blank node with
    /// `rdf:first`), else the value itself.
    fn one_or_list(&self, value: Term) -> Result<Vec<Term>, ShaclError> {
        let is_list = match &value {
            Term::NamedNode(n) => n.as_ref() == rdf::NIL,
            Term::BlankNode(_) => self.g.object(&value, rdf::FIRST).is_some(),
            _ => false,
        };
        if is_list {
            list(self.g, &value)
        } else {
            Ok(vec![value])
        }
    }

    fn shapes_of(&mut self, list_head: &Term, depth: usize) -> Result<Vec<ShapeId>, ShaclError> {
        list(self.g, list_head)?
            .iter()
            .map(|m| self.shape(m, depth + 1))
            .collect()
    }

    fn shape(&mut self, node: &Term, depth: usize) -> Result<ShapeId, ShaclError> {
        if let Some(&id) = self.shapes.by_node.get(node) {
            return Ok(id);
        }
        if subject(node).is_none() {
            return Err(bad(format!("{node} cannot be a shape")));
        }
        if depth > 256 {
            return Err(bad(format!("shapes nested too deep at {node}")));
        }
        let id = ShapeId(self.shapes.shapes.len() as u32);
        self.shapes.by_node.insert(node.clone(), id);
        self.shapes.shapes.push(Shape {
            node: node.clone(),
            path: None,
            targets: Vec::new(),
            components: Vec::new(),
            deactivated: false,
            severity: sh::VIOLATION.into(),
            severities: Vec::new(),
            messages: Vec::new(),
            values: Vec::new(),
            default_value: None,
            iri: match node {
                Term::NamedNode(n) => n.clone(),
                // Named in `Compiler::name_blank_shapes`.
                _ => NamedNode::new_unchecked("urn:x-tripletrail-shacl:shape:"),
            },
        });

        let path = match self.objects(node, sh::PATH).first() {
            Some(p) => Some(Path::parse(self.g, p)?),
            None => None,
        };
        let deactivated = self.flag(node, sh::DEACTIVATED);

        let mut targets = Vec::new();
        for t in self.objects(node, sh::TARGET_NODE) {
            targets.push(Target::Node(t));
        }
        for t in self.objects(node, sh::TARGET_CLASS) {
            targets.push(Target::Class(t));
        }
        for t in self.objects(node, sh::TARGET_SUBJECTS_OF) {
            targets.push(Target::SubjectsOf(self.iri(
                node,
                sh::TARGET_SUBJECTS_OF,
                t,
            )?));
        }
        for t in self.objects(node, sh::TARGET_OBJECTS_OF) {
            targets.push(Target::ObjectsOf(self.iri(
                node,
                sh::TARGET_OBJECTS_OF,
                t,
            )?));
        }
        for t in self.objects(node, sh::TARGET_WHERE) {
            targets.push(Target::Where(self.shape(&t, depth + 1)?));
        }
        for t in self.objects(node, sh::TARGET) {
            let q = self.target_query(&t)?;
            self.shapes.target_queries.push(q);
            targets.push(Target::Sparql(
                (self.shapes.target_queries.len() - 1) as u32,
            ));
        }
        let types = self.objects(node, rdf::TYPE);
        let is_class = types.iter().any(|t| {
            t.as_ref() == rdfs::CLASS.into()
                || matches!(t, Term::NamedNode(n) if n.as_str() == "http://www.w3.org/2002/07/owl#Class")
        });
        let is_shape = types.iter().any(|t| {
            t.as_ref() == sh::NODE_SHAPE.into() || t.as_ref() == sh::PROPERTY_SHAPE.into()
        });
        // `sh:ShapeClass` (SHACL 1.2) is a subclass of both `rdfs:Class` and `sh:NodeShape`.
        let shape_class = types.iter().any(|t| t.as_ref() == sh::SHAPE_CLASS.into());
        if (is_class && is_shape) || shape_class {
            targets.push(Target::Class(node.clone()));
        }

        let mut cs = Vec::new();
        if let Some(n) = self.integer(node, sh::MIN_COUNT)? {
            cs.push(Component::MinCount(n));
        }
        if let Some(n) = self.integer(node, sh::MAX_COUNT)? {
            cs.push(Component::MaxCount(n));
        }
        for v in self.objects(node, sh::HAS_VALUE) {
            cs.push(Component::HasValue(v));
        }
        for l in self.objects(node, sh::IN) {
            cs.push(Component::In(list(self.g, &l)?.into_iter().collect()));
        }
        for value in self.objects(node, sh::NODE_KIND) {
            let mut mask = 0;
            for k in self.one_or_list(value)? {
                let kind = match &k {
                    Term::NamedNode(n) => match n.as_str().strip_prefix(sh::NS) {
                        Some("IRI") => KIND_IRI,
                        Some("BlankNode") => KIND_BLANK,
                        Some("Literal") => KIND_LITERAL,
                        Some("BlankNodeOrIRI") => KIND_BLANK | KIND_IRI,
                        Some("BlankNodeOrLiteral") => KIND_BLANK | KIND_LITERAL,
                        Some("IRIOrLiteral") => KIND_IRI | KIND_LITERAL,
                        Some("TripleTerm") => KIND_TRIPLE,
                        _ => 0,
                    },
                    _ => 0,
                };
                if kind == 0 {
                    return Err(bad(format!("{node}: unknown sh:nodeKind {k}")));
                }
                mask |= kind;
            }
            cs.push(Component::NodeKind(mask));
        }
        for value in self.objects(node, sh::DATATYPE) {
            let types = self
                .one_or_list(value)?
                .into_iter()
                .map(|d| self.iri(node, sh::DATATYPE, d))
                .collect::<Result<_, _>>()?;
            cs.push(Component::Datatype(types));
        }
        for v in self.objects(node, sh::MIN_EXCLUSIVE) {
            cs.push(Component::MinExclusive(v));
        }
        for v in self.objects(node, sh::MIN_INCLUSIVE) {
            cs.push(Component::MinInclusive(v));
        }
        for v in self.objects(node, sh::MAX_EXCLUSIVE) {
            cs.push(Component::MaxExclusive(v));
        }
        for v in self.objects(node, sh::MAX_INCLUSIVE) {
            cs.push(Component::MaxInclusive(v));
        }
        if let Some(n) = self.integer(node, sh::MIN_LENGTH)? {
            cs.push(Component::MinLength(n));
        }
        if let Some(n) = self.integer(node, sh::MAX_LENGTH)? {
            cs.push(Component::MaxLength(n));
        }
        let flags = self
            .objects(node, sh::FLAGS)
            .first()
            .and_then(|f| match f {
                Term::Literal(l) => Some(l.value().to_owned()),
                _ => None,
            })
            .unwrap_or_default();
        for p in self.objects(node, sh::PATTERN) {
            let Term::Literal(p) = p else {
                return Err(bad(format!("{node}: sh:pattern must be a string")));
            };
            cs.push(Component::Pattern(regex(p.value(), &flags)?));
        }
        for l in self.objects(node, sh::LANGUAGE_IN) {
            let ranges = list(self.g, &l)?
                .into_iter()
                .map(|t| match t {
                    Term::Literal(l) => Ok(l.value().to_owned()),
                    other => Err(bad(format!("{node}: sh:languageIn holds {other}"))),
                })
                .collect::<Result<_, _>>()?;
            cs.push(Component::LanguageIn(ranges));
        }
        if self.flag(node, sh::UNIQUE_LANG) {
            cs.push(Component::UniqueLang);
        }
        for value in self.objects(node, sh::CLASS) {
            cs.push(Component::Class(self.one_or_list(value)?));
        }
        for (p, make) in [
            (sh::EQUALS, Component::Equals as fn(Path) -> Component),
            (sh::DISJOINT, Component::Disjoint),
            (sh::LESS_THAN, Component::LessThan),
            (sh::LESS_THAN_OR_EQUALS, Component::LessThanOrEquals),
            (sh::SUBSET_OF, Component::SubsetOf),
        ] {
            for o in self.objects(node, p) {
                cs.push(make(Path::parse(self.g, &o)?));
            }
        }
        let by_types = self
            .objects(node, sh::CLOSED)
            .iter()
            .any(|t| t.as_ref() == sh::BY_TYPES.into());
        if self.flag(node, sh::CLOSED) || by_types {
            let mut allowed = FxHashSet::default();
            for l in self.objects(node, sh::IGNORED_PROPERTIES) {
                for t in list(self.g, &l)? {
                    allowed.insert(self.iri(node, sh::IGNORED_PROPERTIES, t)?);
                }
            }
            let by_types = if by_types {
                allowed.insert(rdf::TYPE.into_owned());
                Some(self.properties_by_type())
            } else {
                None
            };
            cs.push(Component::Closed { allowed, by_types });
        }
        for s in self.objects(node, sh::NOT) {
            cs.push(Component::Not(self.shape(&s, depth + 1)?));
        }
        for l in self.objects(node, sh::AND) {
            cs.push(Component::And(self.shapes_of(&l, depth)?));
        }
        for l in self.objects(node, sh::OR) {
            cs.push(Component::Or(self.shapes_of(&l, depth)?));
        }
        for l in self.objects(node, sh::XONE) {
            cs.push(Component::Xone(self.shapes_of(&l, depth)?));
        }
        for s in self.objects(node, sh::NODE) {
            cs.push(Component::Node(self.shape(&s, depth + 1)?));
        }
        for s in self.objects(node, sh::PROPERTY) {
            let p = self.shape(&s, depth + 1)?;
            cs.push(Component::Property(p));
        }
        if let Some(s) = self.objects(node, sh::QUALIFIED_VALUE_SHAPE).first() {
            let shape = self.shape(s, depth + 1)?;
            cs.push(Component::Qualified {
                shape,
                min: self.integer(node, sh::QUALIFIED_MIN_COUNT)?,
                max: self.integer(node, sh::QUALIFIED_MAX_COUNT)?,
                disjoint: self.flag(node, sh::QUALIFIED_VALUE_SHAPES_DISJOINT),
                siblings: Vec::new(),
            });
        }
        for s in self.objects(node, sh::MEMBER_SHAPE) {
            cs.push(Component::MemberShape(self.shape(&s, depth + 1)?));
        }
        if let Some(n) = self.integer(node, sh::MIN_LIST_LENGTH)? {
            cs.push(Component::MinListLength(n));
        }
        if let Some(n) = self.integer(node, sh::MAX_LIST_LENGTH)? {
            cs.push(Component::MaxListLength(n));
        }
        if self.flag(node, sh::UNIQUE_MEMBERS) {
            cs.push(Component::UniqueMembers);
        }
        for value in self.objects(node, sh::ROOT_CLASS) {
            cs.push(Component::RootClass(self.one_or_list(value)?));
        }
        if self.flag(node, sh::SINGLE_LINE) {
            cs.push(Component::SingleLine);
        }
        if let Some(p) = &path {
            let required = self.flag(node, sh::REIFICATION_REQUIRED);
            for s in self.objects(node, sh::REIFIER_SHAPE) {
                cs.push(Component::ReifierShape {
                    shape: self.shape(&s, depth + 1)?,
                    required,
                    path: p.clone(),
                });
            }
        }
        for s in self.objects(node, sh::SOME_VALUE) {
            cs.push(Component::SomeValue(self.shape(&s, depth + 1)?));
        }
        for value in self.objects(node, sh::UNIQUE_VALUES_FOR) {
            let properties = self
                .one_or_list(value)?
                .into_iter()
                .map(|t| self.iri(node, sh::UNIQUE_VALUES_FOR, t))
                .collect::<Result<_, _>>()?;
            cs.push(Component::UniqueValuesFor {
                shape: id,
                properties,
            });
        }
        for c in self.objects(node, sh::SPARQL) {
            if self.flag(&c, sh::DEACTIVATED) {
                continue;
            }
            let Some(text) = self.text(&c, sh::SELECT) else {
                return Err(bad(format!("{node}: sh:sparql {c} has no sh:select")));
            };
            let prefixes = sparql::prefixes(self.g, &c)?;
            let query = sparql::parse(&text, &prefixes, path.as_ref(), &c)?;
            sparql::check_prebinding(&query, &["this", "currentShape", "shapesGraph"], &c)?;
            let check = self.select_check(
                id,
                query,
                node,
                Vec::new(),
                false,
                &c,
                sh::SPARQL_CONSTRAINT_COMPONENT.into(),
            )?;
            cs.push(check);
        }
        if path.is_some() && self.flag(node, tts::ORDERED_PERIOD) {
            for (i, (text, message)) in ORDERED_PERIOD.into_iter().enumerate() {
                let query = sparql::parse(text, &[], path.as_ref(), node)?;
                let check = self.select_check(
                    id,
                    query,
                    node,
                    Vec::new(),
                    false,
                    node,
                    tts::ORDERED_PERIOD_CONSTRAINT_COMPONENT.into(),
                )?;
                if let Component::Sparql(k) = check {
                    let c = &mut self.shapes.checks[k as usize];
                    c.messages = vec![oxigraph::model::Literal::new_simple_literal(message).into()];
                    c.whole = true;
                    c.on_store = true;
                    if i == 0 {
                        c.ordered_period = path.as_ref().map(|p| p.to_sparql());
                    }
                }
                cs.push(check);
            }
        }
        for def in Rc::clone(&self.components).iter() {
            cs.extend(self.component_checks(id, node, path.as_ref(), def)?);
        }
        let mut rules = Vec::new();
        if !deactivated {
            for r in self.objects(node, sh::RULE) {
                if let Some(rule) = self.rule(id, node, &r, depth)? {
                    rules.push(rule);
                }
            }
        }
        self.shapes.rules.extend(rules);
        let mut cs: Vec<(Component, Option<Term>)> = cs
            .into_iter()
            .map(|c| {
                let severity = self.annotated_severity(node, &c);
                (c, severity)
            })
            .collect();
        cs.sort_by_key(|(c, _)| c.cost());
        let (cs, severities) = cs.into_iter().unzip();

        let severity = self.objects(node, sh::SEVERITY).into_iter().next();
        let messages = self.objects(node, sh::MESSAGE);
        // SHACL 1.2 node expressions at `sh:values` and `sh:defaultValue`: Core defines only
        // constants (IRIs and literals), and only property shapes have value nodes to add to.
        let constant = |t: &Term| !matches!(t, Term::BlankNode(_));
        let (values, default_value) = if path.is_some() {
            (
                self.objects(node, sh::VALUES)
                    .into_iter()
                    .filter(constant)
                    .collect(),
                self.objects(node, sh::DEFAULT_VALUE)
                    .into_iter()
                    .find(constant),
            )
        } else {
            (Vec::new(), None)
        };
        let s = &mut self.shapes.shapes[id.0 as usize];
        s.path = path;
        s.values = values;
        s.default_value = default_value;
        s.deactivated = deactivated;
        s.components = cs;
        s.severities = severities;
        if let Some(severity) = severity {
            s.severity = severity;
        }
        s.messages = messages;
        if !targets.is_empty() {
            self.shapes.targeted.push(id);
        }
        s.targets = targets;
        Ok(id)
    }

    /// The string value of `node p`, if any.
    fn text(&self, node: &Term, p: NamedNodeRef<'_>) -> Option<String> {
        match self.objects(node, p).into_iter().next()? {
            Term::Literal(l) => Some(l.value().to_owned()),
            _ => None,
        }
    }

    /// The parameters (`sh:parameter`) of a constraint component or target type.
    fn params(&self, node: &Term) -> Result<Vec<Param>, ShaclError> {
        let mut out = Vec::new();
        for p in self.objects(node, sh::PARAMETER) {
            let Some(Term::NamedNode(path)) = self.objects(&p, sh::PATH).into_iter().next() else {
                return Err(bad(format!(
                    "{node}: parameter {p} needs an IRI as sh:path"
                )));
            };
            out.push(Param {
                name: local_name(&path).to_owned(),
                optional: self.flag(&p, sh::OPTIONAL),
                path,
            });
        }
        Ok(out)
    }

    /// The SPARQL-based constraint components of the shapes graph.
    fn components(&self) -> Result<Vec<ComponentDef>, ShaclError> {
        let mut out = Vec::new();
        // SHACL instances of sh:ConstraintComponent: typed with it or a subclass of it.
        let mut classes: Vec<Term> = vec![sh::CONSTRAINT_COMPONENT.into_owned().into()];
        let mut i = 0;
        while i < classes.len() && classes.len() < 256 {
            let mut sub = Vec::new();
            self.g.subjects(rdfs::SUB_CLASS_OF, &classes[i], &mut sub);
            for c in sub {
                if !classes.contains(&c) {
                    classes.push(c);
                }
            }
            i += 1;
        }
        let mut nodes = Vec::new();
        for class in &classes {
            self.g.subjects(rdf::TYPE, class, &mut nodes);
        }
        crate::path::dedup(&mut nodes);
        for node in nodes {
            let validator = |p| -> Result<Option<ValidatorDef>, ShaclError> {
                let Some(v) = self.objects(&node, p).into_iter().next() else {
                    return Ok(None);
                };
                let (text, ask) = match (self.text(&v, sh::ASK), self.text(&v, sh::SELECT)) {
                    (Some(t), _) => (t, true),
                    (None, Some(t)) => (t, false),
                    (None, None) => {
                        return Err(bad(format!(
                            "{node}: validator {v} has no sh:ask or sh:select"
                        )));
                    }
                };
                Ok(Some(ValidatorDef {
                    prefixes: sparql::prefixes(self.g, &v)?,
                    node: v,
                    text,
                    ask,
                }))
            };
            out.push(ComponentDef {
                params: self.params(&node)?,
                validator: validator(sh::VALIDATOR)?,
                node_validator: validator(sh::NODE_VALIDATOR)?,
                property_validator: validator(sh::PROPERTY_VALIDATOR)?,
                node,
            });
        }
        Ok(out)
    }

    /// A SELECT check (a SPARQL-based constraint, a SELECT validator or a built-in check
    /// such as [`ORDERED_PERIOD`]'s) of shape `id`.
    #[allow(clippy::too_many_arguments)]
    fn select_check(
        &mut self,
        id: ShapeId,
        mut query: Query,
        shape: &Term,
        mut constants: Vec<(spargebra::term::Variable, Term)>,
        bind_value: bool,
        from: &Term,
        source: Term,
    ) -> Result<Component, ShaclError> {
        let messages = self.objects(from, sh::MESSAGE);
        let Query::Select { pattern, .. } = &mut query else {
            return Err(bad(format!("{from}: expected a SELECT query")));
        };
        constants.push((var("currentShape"), shape.clone()));
        let bound = bound_variables(&constants);
        let batch =
            sparql::project(pattern, &var("this")) && !sparql::limits_bound(pattern, &bound, true);
        let slice = batch.then(|| sparql::take_slice(pattern)).flatten();
        let constraint = (source == sh::SPARQL_CONSTRAINT_COMPONENT.into()).then(|| from.clone());
        self.shapes.checks.push(SparqlCheck {
            shape: id,
            query: ShapeQuery { query, constants },
            ask: false,
            bind_value,
            batch,
            slice,
            whole: false,
            on_store: false,
            ordered_period: None,
            source,
            messages,
            constraint,
        });
        Ok(Component::Sparql((self.shapes.checks.len() - 1) as u32))
    }

    /// The checks a SPARQL-based constraint component adds to shape `id`: one per
    /// combination of its parameter values, if the shape has every mandatory parameter.
    fn component_checks(
        &mut self,
        id: ShapeId,
        shape: &Term,
        path: Option<&Path>,
        def: &ComponentDef,
    ) -> Result<Vec<Component>, ShaclError> {
        if def.params.is_empty() {
            return Ok(Vec::new());
        }
        let mut values = Vec::new();
        for p in &def.params {
            let vs = self.objects(shape, p.path.as_ref());
            if vs.is_empty() && !p.optional {
                return Ok(Vec::new());
            }
            values.push((p.clone(), vs));
        }
        let validator = match path {
            None => def.node_validator.as_ref().or(def.validator.as_ref()),
            Some(_) => def.property_validator.as_ref().or(def.validator.as_ref()),
        };
        // Without a validator for this kind of shape, the component is ignored.
        let Some(v) = validator else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for combo in combinations(&values) {
            let constants: Vec<_> = combo.into_iter().map(|(n, t)| (var(&n), t)).collect();
            let query = sparql::parse(&v.text, &v.prefixes, path, &v.node)
                .map_err(|e| bad(format!("{}: {e}", def.node)))?;
            let mut prebound = vec!["this", "value", "currentShape", "shapesGraph"];
            prebound.extend(def.params.iter().map(|p| p.name.as_str()));
            sparql::check_prebinding(&query, &prebound, &v.node)?;
            if !v.ask {
                out.push(self.select_check(
                    id,
                    query,
                    shape,
                    constants,
                    path.is_none(),
                    &v.node,
                    def.node.clone(),
                )?);
                continue;
            }
            let Query::Ask {
                pattern, base_iri, ..
            } = query
            else {
                return Err(bad(format!("{}: sh:ask needs an ASK query", v.node)));
            };
            let mut constants = constants;
            constants.push((var("currentShape"), shape.clone()));
            // The parser projects the query's variables (`SELECT *`): projected differently.
            // A `LIMIT` leaves the answer of an ASK as it is, unless it is 0.
            let mut pattern = pattern;
            if matches!(&pattern, GraphPattern::Slice { start: 0, length, .. } if *length != Some(0))
            {
                sparql::take_slice(&mut pattern);
            }
            let pattern = match pattern {
                GraphPattern::Project { inner, .. } => *inner,
                other => other,
            };
            let batch = !sparql::limits_bound(&pattern, &bound_variables(&constants), false);
            let query = Query::Select {
                dataset: None,
                pattern: GraphPattern::Distinct {
                    inner: Box::new(GraphPattern::Project {
                        inner: Box::new(pattern),
                        variables: vec![var("this"), var("value")],
                    }),
                },
                base_iri,
            };
            self.shapes.checks.push(SparqlCheck {
                shape: id,
                query: ShapeQuery { query, constants },
                ask: true,
                bind_value: false,
                batch,
                slice: None,
                whole: false,
                on_store: false,
                ordered_period: None,
                source: def.node.clone(),
                messages: self.objects(&v.node, sh::MESSAGE),
                constraint: None,
            });
            out.push(Component::Sparql((self.shapes.checks.len() - 1) as u32));
        }
        Ok(out)
    }

    /// A SPARQL-based target (`sh:select`), or an instance of a SPARQL-based target type.
    fn target_query(&self, t: &Term) -> Result<ShapeQuery, ShaclError> {
        let select = |q: &Term, constants| -> Result<ShapeQuery, ShaclError> {
            let text = self
                .text(q, sh::SELECT)
                .ok_or_else(|| bad(format!("{q}: a SPARQL target needs sh:select")))?;
            let prefixes = sparql::prefixes(self.g, q)?;
            let query = sparql::parse(&text, &prefixes, None, q)?;
            if !matches!(query, Query::Select { .. }) {
                return Err(bad(format!("{q}: a target needs a SELECT query")));
            }
            Ok(ShapeQuery { query, constants })
        };
        if self.text(t, sh::SELECT).is_some() {
            return select(t, Vec::new());
        }
        for ty in self.objects(t, rdf::TYPE) {
            if self.text(&ty, sh::SELECT).is_none() {
                continue;
            }
            let mut constants = Vec::new();
            for p in self.params(&ty)? {
                match self.objects(t, p.path.as_ref()).into_iter().next() {
                    Some(v) => constants.push((var(&p.name), v)),
                    None if p.optional => {}
                    None => {
                        return Err(bad(format!(
                            "target {t} of type {ty} has no value for {}",
                            p.path
                        )));
                    }
                }
            }
            return select(&ty, constants);
        }
        Err(bad(format!(
            "sh:target {t}: neither sh:select nor a SPARQL-based target type"
        )))
    }

    /// A rule (`sh:rule`) of shape `id`, or `None` when it is deactivated.
    fn rule(
        &mut self,
        id: ShapeId,
        shape: &Term,
        r: &Term,
        depth: usize,
    ) -> Result<Option<Rule>, ShaclError> {
        if self.flag(r, sh::DEACTIVATED) {
            return Ok(None);
        }
        let order = match self.objects(r, sh::ORDER).first() {
            None => 0.0,
            Some(o) => {
                number(o).ok_or_else(|| bad(format!("{r}: sh:order {o} is not a number")))?
            }
        };
        let mut conditions = Vec::new();
        for c in self.objects(r, sh::CONDITION) {
            conditions.push(self.shape(&c, depth + 1)?);
        }
        let kind = if let Some(text) = self.text(r, sh::CONSTRUCT) {
            let prefixes = sparql::prefixes(self.g, r)?;
            let query = sparql::parse(&text, &prefixes, None, r)?;
            if !matches!(query, Query::Construct { .. }) {
                return Err(bad(format!("{r}: sh:construct needs a CONSTRUCT query")));
            }
            RuleKind::Sparql(ShapeQuery {
                query,
                constants: vec![(var("currentShape"), shape.clone())],
            })
        } else {
            let part = |c: &mut Self, p| -> Result<NodeExpr, ShaclError> {
                let Some(e) = c.objects(r, p).into_iter().next() else {
                    return Err(bad(format!("{r}: a triple rule needs {p}")));
                };
                c.expr(&e, depth + 1)
            };
            if self.objects(r, sh::SUBJECT).is_empty() {
                return Err(bad(format!(
                    "{r}: a rule needs sh:construct (sh:SPARQLRule) or sh:subject, sh:predicate and sh:object (sh:TripleRule)"
                )));
            }
            RuleKind::Triple {
                subject: part(self, sh::SUBJECT)?,
                predicate: part(self, sh::PREDICATE)?,
                object: part(self, sh::OBJECT)?,
            }
        };
        Ok(Some(Rule {
            shape: id,
            node: r.clone(),
            order,
            conditions,
            kind,
        }))
    }

    /// A node expression (SHACL-AF): `sh:this`, a constant, a path (`sh:path`, with
    /// `sh:nodes`), a filter shape (`sh:filterShape`, with `sh:nodes`), `sh:intersection` or
    /// `sh:union`.
    fn expr(&mut self, e: &Term, depth: usize) -> Result<NodeExpr, ShaclError> {
        if depth > 64 {
            return Err(bad(format!("node expression {e} is nested too deep")));
        }
        take(&mut self.left)?;
        if e.as_ref() == sh::THIS.into() {
            return Ok(NodeExpr::This);
        }
        if !matches!(e, Term::BlankNode(_)) {
            return Ok(NodeExpr::Constant(e.clone()));
        }
        let nodes = |c: &mut Self| -> Result<Box<NodeExpr>, ShaclError> {
            Ok(Box::new(match c.objects(e, sh::NODES).into_iter().next() {
                Some(n) => c.expr(&n, depth + 1)?,
                None => NodeExpr::This,
            }))
        };
        if let Some(p) = self.objects(e, sh::PATH).into_iter().next() {
            let path = Path::parse(self.g, &p)?;
            return Ok(NodeExpr::Path {
                path,
                nodes: nodes(self)?,
            });
        }
        if let Some(s) = self.objects(e, sh::FILTER_SHAPE).into_iter().next() {
            let shape = self.shape(&s, depth + 1)?;
            return Ok(NodeExpr::Filter {
                shape,
                nodes: nodes(self)?,
            });
        }
        for (p, union) in [(sh::INTERSECTION, false), (sh::UNION, true)] {
            if let Some(l) = self.objects(e, p).into_iter().next() {
                let members = list(self.g, &l)?
                    .iter()
                    .map(|m| self.expr(m, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok(if union {
                    NodeExpr::Union(members)
                } else {
                    NodeExpr::Intersection(members)
                });
            }
        }
        Err(bad(format!("{e} is not a supported node expression")))
    }

    /// For `sh:closed sh:ByTypes` (SHACL 1.2): for each node of the shapes graph a type can
    /// name, the IRI properties SHACL's `collectProperties` reaches from it: those of its
    /// `sh:property/sh:path`; for a class, those of its superclasses and of the shapes that
    /// target it with `sh:targetClass`; for a node shape, those of its `sh:node` shapes. Nodes
    /// that reach none are left out.
    fn properties_by_type(&mut self) -> std::sync::Arc<FxHashMap<Term, FxHashSet<NamedNode>>> {
        if let Some(m) = &self.by_type {
            return std::sync::Arc::clone(m);
        }
        let g = self.g;
        let mut keys = FxHashSet::default();
        let mut pairs = Vec::new();
        for (p, subjects) in [
            (sh::PROPERTY, true),
            (rdfs::SUB_CLASS_OF, true),
            (sh::NODE, true),
            (sh::TARGET_CLASS, false),
        ] {
            g.with_predicate(p, &mut pairs);
            keys.extend(pairs.drain(..).map(|(s, o)| if subjects { s } else { o }));
        }
        let typed = |s: &Term, kinds: &[NamedNodeRef<'_>]| {
            let mut types = Vec::new();
            g.objects(s, rdf::TYPE, &mut types);
            types
                .iter()
                .any(|t| kinds.iter().any(|k| *t == Term::from(k.into_owned())))
        };
        let owl_class = NamedNodeRef::new_unchecked("http://www.w3.org/2002/07/owl#Class");
        let mut out = FxHashMap::default();
        for key in keys {
            let mut props = FxHashSet::default();
            let mut seen = FxHashSet::default();
            let mut stack = vec![key.clone()];
            let mut found = Vec::new();
            while let Some(s) = stack.pop() {
                if !seen.insert(s.clone()) {
                    continue;
                }
                found.clear();
                g.objects(&s, sh::PROPERTY, &mut found);
                for p in &found {
                    if let Some(Term::NamedNode(path)) = g.object(p, sh::PATH) {
                        props.insert(path);
                    }
                }
                if typed(&s, &[rdfs::CLASS, owl_class, sh::SHAPE_CLASS]) {
                    g.objects(&s, rdfs::SUB_CLASS_OF, &mut stack);
                    g.subjects(sh::TARGET_CLASS, &s, &mut stack);
                }
                if typed(&s, &[sh::NODE_SHAPE, sh::SHAPE_CLASS]) {
                    g.objects(&s, sh::NODE, &mut stack);
                }
            }
            if !props.is_empty() {
                out.insert(key, props);
            }
        }
        let out = std::sync::Arc::new(out);
        self.by_type = Some(std::sync::Arc::clone(&out));
        out
    }

    /// Fills in what needs every shape compiled: the properties a closed shape allows, and the
    /// siblings of disjoint qualified value shapes.
    fn finish(&mut self) {
        let shapes = &self.shapes.shapes;
        let mut allowed_of = Vec::new();
        let mut siblings_of: FxHashMap<ShapeId, Vec<ShapeId>> = FxHashMap::default();
        for (i, s) in shapes.iter().enumerate() {
            let properties: Vec<ShapeId> = s
                .components
                .iter()
                .filter_map(|c| match c {
                    Component::Property(p) => Some(*p),
                    _ => None,
                })
                .collect();
            if s.components
                .iter()
                .any(|c| matches!(c, Component::Closed { by_types: None, .. }))
            {
                let allowed: Vec<NamedNode> = properties
                    .iter()
                    .filter_map(|p| shapes[p.0 as usize].path.as_ref()?.as_predicate().cloned())
                    .collect();
                allowed_of.push((i, allowed));
            }
            let qualified = |p: &ShapeId| {
                shapes[p.0 as usize]
                    .components
                    .iter()
                    .find_map(|c| match c {
                        Component::Qualified { shape, .. } => Some(*shape),
                        _ => None,
                    })
            };
            for p in &properties {
                let siblings = properties
                    .iter()
                    .filter(|q| *q != p)
                    .filter_map(qualified)
                    .collect::<Vec<_>>();
                siblings_of.entry(*p).or_default().extend(siblings);
            }
        }
        for (i, allowed) in allowed_of {
            for c in &mut self.shapes.shapes[i].components {
                if let Component::Closed {
                    allowed: a,
                    by_types: None,
                } = c
                {
                    a.extend(allowed.iter().cloned());
                }
            }
        }
        for (p, siblings) in siblings_of {
            for c in &mut self.shapes.shapes[p.0 as usize].components {
                if let Component::Qualified {
                    disjoint: true,
                    siblings: s,
                    ..
                } = c
                {
                    s.extend(siblings.iter().copied());
                    s.sort();
                    s.dedup();
                }
            }
        }
    }
}

impl Compiler<'_> {
    /// Gives each blank node shape its stable IRI (see [`Shape::iri`]).
    fn name_blank_shapes(&mut self) -> Result<(), ShaclError> {
        let g = self.g;
        for s in &mut self.shapes.shapes {
            if !matches!(s.node, Term::BlankNode(_)) {
                continue;
            }
            let mut text = String::new();
            written(g, &s.node, &mut Vec::new(), &mut text, &mut self.left)?;
            let hash = fnv1a(text.as_bytes());
            s.iri = NamedNode::new_unchecked(match named_ancestor(g, &s.node) {
                Some(a) if a.as_str().contains('#') => format!("{}-{hash:016x}", a.as_str()),
                Some(a) => format!("{}#{hash:016x}", a.as_str()),
                None => format!("urn:x-tripletrail-shacl:shape:{hash:016x}"),
            });
        }
        Ok(())
    }
}

/// 64-bit FNV-1a: fixed by its definition, so the same in every build and run.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Appends `t` written out: an IRI or literal in N-Triples, a blank node as `[ p o ; … ]` with
/// its triples written out the same way and sorted (`[ … ]` for one it is already inside).
fn written(
    g: &dyn DataGraph,
    t: &Term,
    inside: &mut Vec<Term>,
    out: &mut String,
    left: &mut usize,
) -> Result<(), ShaclError> {
    use std::fmt::Write;
    take(left)?;
    if !matches!(t, Term::BlankNode(_)) {
        let _ = write!(out, "{t}");
        return Ok(());
    }
    if inside.contains(t) {
        out.push_str("[ … ]");
        return Ok(());
    }
    inside.push(t.clone());
    let mut pairs = Vec::new();
    g.outgoing(t, &mut pairs);
    let mut parts: Vec<String> = pairs
        .iter()
        .map(|(p, o)| {
            let mut part = format!("{p} ");
            written(g, o, inside, &mut part, left)?;
            Ok(part)
        })
        .collect::<Result<_, ShaclError>>()?;
    inside.pop();
    parts.sort_unstable();
    out.push_str("[ ");
    out.push_str(&parts.join(" ; "));
    out.push_str(" ]");
    Ok(())
}

/// The IRI nearest to blank node `t` among the subjects that refer to it, through blank
/// nodes (the list nodes of `sh:or`, an inline node shape), breadth first; at one distance,
/// the least IRI.
fn named_ancestor(g: &dyn DataGraph, t: &Term) -> Option<NamedNode> {
    let mut seen: FxHashSet<Term> = FxHashSet::default();
    let mut level = vec![t.clone()];
    seen.insert(t.clone());
    let mut triples = Vec::new();
    while !level.is_empty() {
        let mut next = Vec::new();
        let mut named: Option<NamedNode> = None;
        for node in &level {
            triples.clear();
            g.triples(None, None, Some(node), &mut triples);
            for tr in &triples {
                let s = tr.0.clone();
                match &s {
                    Term::NamedNode(n) => {
                        if named.as_ref().is_none_or(|m| n.as_str() < m.as_str()) {
                            named = Some(n.clone());
                        }
                    }
                    _ => {
                        if seen.insert(s.clone()) {
                            next.push(s);
                        }
                    }
                }
            }
        }
        if named.is_some() {
            return named;
        }
        level = next;
    }
    None
}

/// What `\i` stands for within brackets: the characters an XML name may start with.
const NAME_START: &str = r":A-Z_a-z\u{C0}-\u{D6}\u{D8}-\u{F6}\u{F8}-\u{2FF}\u{370}-\u{37D}\u{37F}-\u{1FFF}\u{200C}-\u{200D}\u{2070}-\u{218F}\u{2C00}-\u{2FEF}\u{3001}-\u{D7FF}\u{F900}-\u{FDCF}\u{FDF0}-\u{FFFD}\u{10000}-\u{EFFFF}";
/// What `\c` stands for besides: the other characters of a name.
const NAME_REST: &str = r"\-.0-9\u{B7}\u{300}-\u{36F}\u{203F}-\u{2040}";

/// `pattern` with what XPath's regular expressions write otherwise than Rust's (#2562): `\i`
/// and `\c`, the characters of XML names, and `[a-z-[aeiou]]`, which leaves out.
fn rust_pattern(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut brackets = 0usize;
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('i') => out.extend(["[", NAME_START, "]"]),
                Some('I') => out.extend(["[^", NAME_START, "]"]),
                Some('c') => out.extend(["[", NAME_START, NAME_REST, "]"]),
                Some('C') => out.extend(["[^", NAME_START, NAME_REST, "]"]),
                next => {
                    out.push(c);
                    out.extend(next);
                }
            },
            '[' => {
                brackets += 1;
                out.push(c);
                if chars.peek() == Some(&'^') {
                    out.extend(chars.next());
                }
            }
            ']' => {
                brackets = brackets.saturating_sub(1);
                out.push(c);
            }
            '-' if brackets > 0 && chars.peek() == Some(&'[') => out.push_str("--"),
            // Two of these are an operator in Rust.
            '&' | '~' if brackets > 0 => out.extend(['\\', c]),
            _ => out.push(c),
        }
    }
    out
}

/// An XPath regular expression with `sh:flags`, as a Rust one.
fn regex(pattern: &str, flags: &str) -> Result<Regex, ShaclError> {
    let mut prefix = String::new();
    let mut quote = false;
    for f in flags.chars() {
        match f {
            'i' | 's' | 'm' | 'x' => {
                if prefix.is_empty() {
                    prefix.push_str("(?");
                }
                prefix.push(f);
            }
            'q' => quote = true,
            _ => return Err(bad(format!("unsupported sh:flags {flags:?}"))),
        }
    }
    if !prefix.is_empty() {
        prefix.push(')');
    }
    let body = if quote {
        regex::escape(pattern)
    } else {
        rust_pattern(pattern)
    };
    Regex::new(&format!("{prefix}{body}")).map_err(|e| bad(format!("sh:pattern {pattern:?}: {e}")))
}

/// The checks of `tts:orderedPeriod` (#313), each a SELECT on a property shape's `$PATH` and
/// its default message. They read periods as `?x tt:hasPeriod ?p` does (#301), with the `tt:`
/// period functions, so they find something only on the TripleTrail engine; elsewhere the
/// functions are unknown and every row is dropped.
///
/// 1. An interval (the value node, or a `time:hasTime` of it) whose earliest beginning is not
///    before its latest end, read as `tt:hasPeriod` reads them: the start of a beginning's
///    period, and an end's own instant when it is a date-time, else the end of its day, month
///    or year. `tt:hasPeriod` gives such an interval no period.
/// 2. Two XSD writings of one instant (the value node, its beginning or end, or those of a
///    `time:hasTime` of it) that have no instant in common: one result for each such pair,
///    the first writing as `sh:value`.
///
/// The evaluator may answer the first itself ([`crate::Evaluator::ordered_period`]): it must
/// give the same solutions.
const ORDERED_PERIOD: [(&str, &str); 2] = [
    (
        r#"PREFIX time: <http://www.w3.org/2006/time#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX dcat: <http://www.w3.org/ns/dcat#>
SELECT $this ?value ?beginning ?end WHERE {
  { SELECT $this ?value ?x (MIN(?s) AS ?beginning) WHERE {
      $this $PATH ?value .
      ?value (time:hasTime)? ?x .
      { ?x time:hasBeginning ?b . ?b tt:hasPeriod ?p }
      UNION { ?x dcat:startDate|<http://schema.org/startDate>|<https://schema.org/startDate> ?d .
              BIND(tt:period(?d) AS ?p) }
      BIND(tt:periodStart(?p) AS ?s)
    } GROUP BY $this ?value ?x }
  { SELECT $this ?value ?x (MAX(?e) AS ?end) WHERE {
      $this $PATH ?value .
      ?value (time:hasTime)? ?x .
      { ?x time:hasEnd ?n . ?n tt:hasPeriod ?p }
      UNION { ?x dcat:endDate|<http://schema.org/endDate>|<https://schema.org/endDate> ?d .
              BIND(tt:period(?d) AS ?p) }
      BIND(IF(tt:isInstant(?p), tt:periodStart(?p), tt:periodEnd(?p)) AS ?e)
    } GROUP BY $this ?value ?x }
  FILTER(?beginning >= ?end)
}"#,
        "The period begins at {?beginning}, not before its end, which runs until {?end}",
    ),
    (
        r#"PREFIX time: <http://www.w3.org/2006/time#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT $this ?value ?first ?second WHERE {
  $this $PATH ?entity .
  ?entity (time:hasTime)?/(time:hasBeginning|time:hasEnd)? ?instant .
  ?instant ?k1 ?first .
  ?instant ?k2 ?second .
  FILTER(?k1 IN (time:inXSDDateTimeStamp, time:inXSDDateTime, time:inXSDDate,
                 time:inXSDgYearMonth, time:inXSDgYear))
  FILTER(?k2 IN (time:inXSDDateTimeStamp, time:inXSDDateTime, time:inXSDDate,
                 time:inXSDgYearMonth, time:inXSDgYear))
  FILTER(STR(?k1) < STR(?k2) || (?k1 = ?k2 && STR(?first) < STR(?second)))
  FILTER(!tt:periodIntersects(?first, ?second))
  BIND(?first AS ?value)
}"#,
        "The writings {?first} and {?second} of one instant have no instant in common",
    ),
];

/// The `sh:deactivated` and `sh:severity` of the reifiers of the shapes graph's triples.
fn annotations(g: &dyn DataGraph) -> FxHashMap<(Term, NamedNode, Term), Annotation> {
    let mut out: FxHashMap<(Term, NamedNode, Term), Annotation> = FxHashMap::default();
    let mut pairs = Vec::new();
    g.with_predicate(rdf::REIFIES, &mut pairs);
    for (r, t) in pairs {
        let Term::Triple(t) = t else { continue };
        let mut values = Vec::new();
        g.objects(&r, sh::DEACTIVATED, &mut values);
        let deactivated = values
            .iter()
            .any(|v| matches!(v, Term::Literal(l) if l.value() == "true"));
        values.clear();
        g.objects(&r, sh::SEVERITY, &mut values);
        let severity = values.into_iter().next();
        if !deactivated && severity.is_none() {
            continue;
        }
        let t = *t;
        let a = out
            .entry((t.subject.into(), t.predicate, t.object))
            .or_default();
        a.deactivated |= deactivated;
        if severity.is_some() {
            a.severity = severity;
        }
    }
    out
}
