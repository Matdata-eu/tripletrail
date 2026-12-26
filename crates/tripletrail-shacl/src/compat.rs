//! Vehicle compatibility rules, compiled with one vehicle's values into plain SHACL.
//!
//! A rule compares a property of the vehicle with a property of what it runs on (an edge, a
//! track, a road segment, ...):
//!
//! ```turtle
//! @prefix compat: <http://w3id.org/tripletrail/compat#> .
//! ex:weight a compat:Rule ;
//!     compat:vehiclePath ex:grossWeight ;        # a SHACL path from the vehicle
//!     compat:edgePath ex:maxWeight ;             # a SHACL path from the focus node
//!     compat:constraint sh:minInclusive ;        # every edge value >= the vehicle's
//!     compat:whenMissing compat:Pass .           # an edge without a value passes (default)
//! ```
//!
//! `compat:constraint` is the SHACL constraint component the vehicle's values are plugged
//! into, applied to the edge's values:
//!
//! - `sh:minInclusive`, `sh:minExclusive`: every edge value is at least (above) the vehicle's
//!   (its highest, when it has several);
//! - `sh:maxInclusive`, `sh:maxExclusive`: every edge value is at most (below) the vehicle's
//!   (its lowest);
//! - `sh:hasValue`: the edge has one of the vehicle's values;
//! - `sh:in`: every edge value is one of the vehicle's.
//!
//! `compat:whenMissing compat:Fail` makes an edge without a value fail, and `compat:Unknown`
//! leaves it open (#941): [`compile_with`] reads it as a pass or as a failure, and an edge that
//! passes the one and fails the other is unknown. `compat:noneValue`
//! names a value the vehicle may have that means "also runs where the edge has none" (say,
//! not electrified, for a bi-mode train): with it, an edge without a value passes, and the
//! none value is not compared. `compat:factor` multiplies the vehicle's value before a
//! numeric comparison (units: a vehicle weight in t against limits in kg is factor 1000).
//!
//! **Options.** With `sh:hasValue` and `sh:in`, `compat:option` says what a vehicle's value
//! stands for (#980): `[ compat:choice ex:Trailer ; compat:accepts ex:Yes ; compat:maybe
//! ex:WithPermit ]`. A vehicle value that is a `compat:choice` is replaced by the edge values
//! its option accepts; any other stands for itself. An edge that passes only thanks to a
//! `compat:maybe` value is unknown. `compat:anyEdge true` passes every edge, one without a
//! value too. With several vehicle values, what any of them accepts is accepted.
//!
//! **Fallback.** `compat:fallbackPath` is the path to read where `compat:edgePath` gives nothing
//! (#943): a track's section of line, a road's class. An edge with a value of its own is not
//! compared with the other one, as it would be with an alternative path.
//!
//! **Implied values.** `compat:implied [ compat:when <shape> ; compat:value ex:LevelN ]` says
//! what it means that an edge has no value, where other data tells (#979): an edge without a
//! value (nor one on the fallback path) that conforms to the SHACL Core shape `compat:when` counts as one with the
//! `compat:value`, or passes the rule when there is none. Where no `compat:when` holds,
//! `compat:noneValue` and `compat:whenMissing` say what a missing value means. Of several that
//! hold, the edge has all the values, and one without a value passes. How a value compares is
//! known when the rules are compiled, so only the `compat:when` shapes are checked per edge.
//!
//! **Ordered categories.** With `compat:rank` (one or more SHACL paths, read in the rules
//! graph from a category to a number), a range constraint compares categories by their
//! ranks: an edge value is accepted when, for every rank, it is at least (`sh:minInclusive`;
//! above, at most, below for the others) the vehicle's value. Several ranks make a partial
//! order (EN 15528 line categories: axle load and mass per metre). A vehicle value is a
//! category (its ranks are compared) or, with a single rank, a number (times
//! `compat:factor`); with several vehicle values, an edge value accepted for any of them
//! passes (a vehicle may list the categories it runs on, or only the lowest). The categories
//! are those of the rules graph with a value for every rank, and the rule compiles to the
//! list of the rejected ones (`sh:not [ sh:in (...) ]`: an unranked edge value passes like a
//! missing one) or, with `compat:whenMissing compat:Fail`, of the accepted ones (`sh:in`).
//! A vehicle value without ranks is ignored.
//!
//! **Records.** A rule with `compat:field` sub-rules compares the vehicle with the records
//! the edge path reaches (a track's load capabilities, each a line category and a speed):
//! with `compat:constraint sh:hasValue` one record passes every field, with `sh:in` every
//! record does. `compat:selectBy` sub-rules pick the records that apply (those whose speed is
//! at least the vehicle's): they are checked only together with a field, so a vehicle with a
//! speed but none of the fields' values is not checked. Each sub-rule's edge path starts at
//! the record; a sub-rule the vehicle has no value for is left out.
//!
//! A rule whose vehicle has no value is not checked. The shape is one `sh:NodeShape` with a
//! property shape per checked rule (and an `sh:or` for `sh:hasValue` rules where a missing
//! value passes).

use crate::graph::DataGraph;
use crate::path::{Path, write_list};
use crate::value::number;
use crate::vocab::{rdf, sh};
use crate::{ShaclError, Shapes, ValidationResult, Validator};
use oxigraph::model::{BlankNode, Graph, Literal, NamedNode, NamedNodeRef, Term, Triple};
use std::collections::{BTreeSet, HashMap};

/// The compatibility vocabulary's namespace.
pub const NS: &str = "http://w3id.org/tripletrail/compat#";

macro_rules! terms {
    ($($name:ident = $local:literal,)*) => {
        $(pub const $name: NamedNodeRef<'static> =
            NamedNodeRef::new_unchecked(concat!("http://w3id.org/tripletrail/compat#", $local));)*
    };
}

terms! {
    RULE = "Rule",
    VEHICLE_PATH = "vehiclePath",
    EDGE_PATH = "edgePath",
    CONSTRAINT = "constraint",
    WHEN_MISSING = "whenMissing",
    PASS = "Pass",
    FAIL = "Fail",
    UNKNOWN = "Unknown",
    NONE_VALUE = "noneValue",
    FACTOR = "factor",
    RANK = "rank",
    FIELD = "field",
    SELECT_BY = "selectBy",
    OPTION = "option",
    CHOICE = "choice",
    ACCEPTS = "accepts",
    MAYBE = "maybe",
    ANY_EDGE = "anyEdge",
    FALLBACK_PATH = "fallbackPath",
    IMPLIED = "implied",
    WHEN = "when",
    VALUE = "value",
}

/// Rules compiled for one vehicle.
#[derive(Debug)]
pub struct Compiled {
    /// The shapes, as SHACL triples.
    pub graph: Graph,
    /// The node shape every focus node is checked against.
    pub shape: Term,
    /// The rules checked, and those skipped because the vehicle has no value for them.
    pub checked: usize,
    pub skipped: usize,
    /// Whether a checked rule has `compat:whenMissing compat:Unknown`, or accepts a value only
    /// as a `compat:maybe`: compiled with the other [`Unknown`], the shapes may answer
    /// otherwise.
    pub open: bool,
    /// The predicates of the rules graph, and those the edges' paths and the ranks read.
    pub reads: BTreeSet<String>,
    /// The predicates the vehicle's paths read.
    pub vehicle_reads: BTreeSet<String>,
    /// Each rule that was compared with the vehicle, and the values its path found (none:
    /// skipped), in order. For the same rules, the same values compile to the same shapes,
    /// whatever the vehicle's name (#942).
    pub vehicle_values: Vec<(Term, Vec<Term>)>,
    /// Each rule that is checked, with where its entries, and those of its sub-rules, are in
    /// [`Compiled::vehicle_values`] (#944).
    pub rules: Vec<(Term, std::ops::Range<usize>)>,
    /// Where the checked rules read the edge's value: their `compat:edgePath`s and
    /// `compat:fallbackPath`s, each once (#2029).
    pub edge_paths: Vec<Path>,
    /// For each shape a rule compiled to (its property shapes, and those of its `compat:field`
    /// and `compat:selectBy` sub-rules), where it came from (#951).
    pub sources: HashMap<Term, Source>,
    /// For each shape a rule compiled to without an `sh:message` of its own, how its message
    /// reads with the edge's value (#1055).
    messages: HashMap<Term, Message>,
}

/// Where a compiled shape came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// The top-level rule (a sub-rule's shapes name the rule of its record).
    pub rule: Term,
    /// The vehicle's values the shape was compiled with (for a record, those of its
    /// `compat:field`s).
    pub vehicle_values: Vec<Term>,
}

impl Compiled {
    /// Whether `focus` has a value for any of the rules, whatever they say of it.
    pub fn has_edge_value(&self, data: &dyn DataGraph, focus: &Term) -> bool {
        self.edge_paths
            .iter()
            .any(|p| !p.values(data, focus).is_empty())
    }

    /// The rule a validation result against [`Compiled::shape`] comes from: that of its
    /// source shape, or else of the first of its `sh:detail`s that has one (a rule whose
    /// missing value passes is an `sh:or` of the node shape, whose details are the rule's).
    pub fn rule_of(&self, result: &ValidationResult<'_>) -> Option<&Term> {
        self.source_of(result).map(|s| &s.rule)
    }

    /// The [`Source`] of a validation result, found as [`Compiled::rule_of`] finds its rule.
    pub fn source_of(&self, result: &ValidationResult<'_>) -> Option<&Source> {
        self.sources
            .get(result.source_shape)
            .or_else(|| result.details.iter().find_map(|d| self.source_of(d)))
    }

    /// The message of a validation result with the edge's value `edge` (one of them, or
    /// `None` when it has none): `Nominal track gauge: the vehicle needs 1435, the edge has
    /// 1668`, naming the rule by its `rdfs:label` (#1055). A rule's own `sh:message`, and a
    /// result of a shape not compiled from a rule, give [`Compiled::message_of`].
    pub fn message(&self, result: &ValidationResult<'_>, edge: Option<&Term>) -> Option<String> {
        fn find<'m>(
            m: &'m HashMap<Term, Message>,
            r: &ValidationResult<'_>,
        ) -> Option<&'m Message> {
            m.get(r.source_shape)
                .or_else(|| r.details.iter().find_map(|d| find(m, d)))
        }
        match find(&self.messages, result) {
            Some(m) => Some(m.with_edge(edge)),
            None => Self::message_of(result),
        }
    }

    /// The message of a validation result: its own `sh:message`, or that of its first
    /// `sh:detail` that has one, as a string: of several languages, the English one. A compiled rule's reads without the edge's
    /// value; [`Compiled::message`] gives it with.
    pub fn message_of(result: &ValidationResult<'_>) -> Option<String> {
        result
            .message_by(|lang| match lang {
                Some(l) if l == "en" || l.starts_with("en-") => 0,
                None => 1,
                Some(_) => 2,
            })
            .map(str::to_owned)
            .or_else(|| result.details.iter().find_map(Self::message_of))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    MinInclusive,
    MinExclusive,
    MaxInclusive,
    MaxExclusive,
    HasValue,
    In,
}

impl Kind {
    fn parse(t: &Term) -> Option<Self> {
        let Term::NamedNode(n) = t else { return None };
        Some(match n.as_str().strip_prefix(sh::NS)? {
            "minInclusive" => Self::MinInclusive,
            "minExclusive" => Self::MinExclusive,
            "maxInclusive" => Self::MaxInclusive,
            "maxExclusive" => Self::MaxExclusive,
            "hasValue" => Self::HasValue,
            "in" => Self::In,
            _ => return None,
        })
    }

    fn component(self) -> NamedNodeRef<'static> {
        match self {
            Self::MinInclusive => sh::MIN_INCLUSIVE,
            Self::MinExclusive => sh::MIN_EXCLUSIVE,
            Self::MaxInclusive => sh::MAX_INCLUSIVE,
            Self::MaxExclusive => sh::MAX_EXCLUSIVE,
            Self::HasValue => sh::HAS_VALUE,
            Self::In => sh::IN,
        }
    }

    /// Whether an edge rank `edge` satisfies the range constraint against a vehicle rank.
    fn admits(self, edge: f64, vehicle: f64) -> bool {
        match self {
            Self::MinInclusive => edge >= vehicle,
            Self::MinExclusive => edge > vehicle,
            Self::MaxInclusive => edge <= vehicle,
            Self::MaxExclusive => edge < vehicle,
            Self::HasValue | Self::In => false,
        }
    }
}

/// The rules of a rules graph: subjects typed `compat:Rule` or with a `compat:edgePath`, in
/// a stable order, without the sub-rules of records.
fn rule_nodes(rules: &dyn DataGraph) -> Vec<Term> {
    let mut pairs = Vec::new();
    rules.with_predicate(rdf::TYPE, &mut pairs);
    let mut nodes: Vec<Term> = pairs
        .drain(..)
        .filter(|(_, o)| o.as_ref() == RULE.into())
        .map(|(s, _)| s)
        .collect();
    rules.with_predicate(EDGE_PATH, &mut pairs);
    nodes.extend(pairs.drain(..).map(|(s, _)| s));
    rules.with_predicate(FIELD, &mut pairs);
    rules.with_predicate(SELECT_BY, &mut pairs);
    let sub: Vec<Term> = pairs.into_iter().map(|(_, o)| o).collect();
    nodes.retain(|n| !sub.contains(n));
    nodes.sort_by_key(|t| t.to_string());
    nodes.dedup();
    nodes
}

fn add(g: &mut Graph, s: &Term, p: NamedNodeRef<'_>, o: impl Into<Term>) {
    let s = match s {
        Term::NamedNode(n) => oxigraph::model::NamedOrBlankNode::from(n.clone()),
        Term::BlankNode(b) => b.clone().into(),
        _ => unreachable!("shape nodes are IRIs or blank nodes"),
    };
    g.insert(&Triple::new(s, p.into_owned(), o.into()));
}

fn blank() -> Term {
    BlankNode::default().into()
}

fn bad(rule: &Term, msg: &str) -> ShaclError {
    ShaclError::Rules(format!("{rule}: {msg}"))
}

/// How the shapes answer where a rule with `compat:whenMissing compat:Unknown` has no edge
/// value to compare, or the edge's value is a `compat:maybe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Unknown {
    #[default]
    Pass,
    Fail,
}

impl Unknown {
    fn other(self) -> Self {
        match self {
            Self::Pass => Self::Fail,
            Self::Fail => Self::Pass,
        }
    }
}

/// What a rule says of an edge without a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Missing {
    #[default]
    Pass,
    Fail,
    Unknown,
}

/// Compiles the rules of `rules` with the values of `vehicle` (read from `vehicles`) into a
/// node shape, at `root` (a blank node when `None`), where what is unknown passes.
pub fn compile(
    rules: &dyn DataGraph,
    vehicles: &dyn DataGraph,
    vehicle: &Term,
    root: Option<NamedNode>,
) -> Result<Compiled, ShaclError> {
    compile_with(rules, vehicles, vehicle, root, Unknown::Pass, None)
}

/// [`compile`], where what is unknown passes or fails, and only the rules of `chosen`, when
/// given, are compiled (#1951): a node there that is not a rule is an error.
pub fn compile_with(
    rules: &dyn DataGraph,
    vehicles: &dyn DataGraph,
    vehicle: &Term,
    root: Option<NamedNode>,
    unknown: Unknown,
    chosen: Option<&[Term]>,
) -> Result<Compiled, ShaclError> {
    let mut nodes = rule_nodes(rules);
    if let Some(chosen) = chosen {
        if let Some(other) = chosen.iter().find(|c| !nodes.contains(c)) {
            return Err(bad(other, "not a rule of the rules graph"));
        }
        nodes.retain(|n| chosen.contains(n));
    }
    let mut c = Compiler {
        rules,
        vehicles,
        vehicle,
        g: Graph::new(),
        reads: BTreeSet::new(),
        vehicle_reads: BTreeSet::new(),
        vehicle_values: Vec::new(),
        unknown,
        open: false,
        rule: None,
        sources: HashMap::new(),
        messages: HashMap::new(),
        values: Vec::new(),
        edge: None,
        edge_paths: Vec::new(),
    };
    let shape: Term = root.map_or_else(blank, Term::from);
    add(&mut c.g, &shape, rdf::TYPE, sh::NODE_SHAPE.into_owned());
    let mut predicates = Vec::new();
    rules.predicates(&mut predicates);
    c.reads
        .extend(predicates.iter().map(|p| p.as_str().to_owned()));
    let (mut checked, mut skipped) = (0, 0);
    let mut compared = Vec::new();
    let mut edge_paths: Vec<Path> = Vec::new();
    for rule in nodes {
        c.rule = Some(rule.clone());
        c.edge_paths.clear();
        let from = c.vehicle_values.len();
        if c.rule(&rule, &shape, 0)? {
            checked += 1;
            compared.push((rule, from..c.vehicle_values.len()));
            for path in c.edge_paths.drain(..) {
                if !edge_paths.contains(&path) {
                    edge_paths.push(path);
                }
            }
        } else {
            skipped += 1;
        }
    }
    Ok(Compiled {
        graph: c.g,
        shape,
        checked,
        skipped,
        open: c.open,
        reads: c.reads,
        vehicle_reads: c.vehicle_reads,
        vehicle_values: c.vehicle_values,
        rules: compared,
        edge_paths,
        sources: c.sources,
        messages: c.messages,
    })
}

/// What a vehicle's value stands for (`compat:option`, #980).
struct Choice {
    choices: Vec<Term>,
    accepts: Vec<Term>,
    maybe: Vec<Term>,
    any_edge: bool,
}

impl Choice {
    /// The options of `rule`.
    fn of(rules: &dyn DataGraph, rule: &Term, kind: Kind) -> Result<Vec<Self>, ShaclError> {
        let mut nodes = Vec::new();
        rules.objects(rule, OPTION, &mut nodes);
        if !nodes.is_empty() && !matches!(kind, Kind::HasValue | Kind::In) {
            return Err(bad(rule, "compat:option goes with sh:hasValue or sh:in"));
        }
        let of = |node: &Term| {
            let all = |p: NamedNodeRef<'_>| {
                let mut values = Vec::new();
                rules.objects(node, p, &mut values);
                values.sort_by_cached_key(Term::to_string);
                values
            };
            let any_edge = match rules.object(node, ANY_EDGE) {
                None => false,
                Some(Term::Literal(l)) if matches!(l.value(), "true" | "1") => true,
                Some(Term::Literal(l)) if matches!(l.value(), "false" | "0") => false,
                Some(_) => return Err(bad(rule, "compat:anyEdge is true or false")),
            };
            let option = Self {
                choices: all(CHOICE),
                accepts: all(ACCEPTS),
                maybe: all(MAYBE),
                any_edge,
            };
            if option.choices.is_empty() {
                return Err(bad(rule, "a compat:option has a compat:choice"));
            }
            if !any_edge && option.accepts.is_empty() && option.maybe.is_empty() {
                return Err(bad(
                    rule,
                    "a compat:option has compat:accepts, compat:maybe or compat:anyEdge true",
                ));
            }
            Ok(option)
        };
        nodes.iter().map(of).collect()
    }

    /// The edge values that the vehicle's `values` accept, and those they may accept; `None`
    /// when one of them accepts every edge.
    fn expand(options: &[Self], values: Vec<Term>) -> Option<(Vec<Term>, Vec<Term>)> {
        let (mut accepted, mut maybe) = (Vec::new(), Vec::new());
        for v in values {
            let mut chosen = false;
            for o in options.iter().filter(|o| o.choices.contains(&v)) {
                if o.any_edge {
                    return None;
                }
                chosen = true;
                accepted.extend_from_slice(&o.accepts);
                maybe.extend_from_slice(&o.maybe);
            }
            if !chosen {
                accepted.push(v);
            }
        }
        let mut seen = std::collections::HashSet::new();
        accepted.retain(|t| seen.insert(t.clone()));
        maybe.retain(|t| seen.insert(t.clone()));
        Some((accepted, maybe))
    }
}

/// What a missing edge value means where other data says so (`compat:implied`, #979).
struct Implied {
    /// The shape of an edge it is for.
    when: Term,
    /// The values such an edge counts as having; none: it passes the rule.
    values: Vec<Term>,
}

impl Implied {
    /// Those of `rule`.
    fn of(rules: &dyn DataGraph, rule: &Term) -> Result<Vec<Self>, ShaclError> {
        let mut nodes = Vec::new();
        rules.objects(rule, IMPLIED, &mut nodes);
        nodes.sort_by_cached_key(Term::to_string);
        let of = |node: &Term| {
            let (mut when, mut values) = (Vec::new(), Vec::new());
            rules.objects(node, WHEN, &mut when);
            rules.objects(node, VALUE, &mut values);
            values.sort_by_cached_key(Term::to_string);
            match when.pop() {
                Some(shape) if when.is_empty() => Ok(Self {
                    when: shape,
                    values,
                }),
                _ => Err(bad(
                    rule,
                    "a compat:implied has one compat:when, the shape of the edges it is for",
                )),
            }
        };
        nodes.iter().map(of).collect()
    }
}

/// What a rule says of an edge without a value, once its values are compared.
struct Absent<'a> {
    edge_path: &'a Path,
    /// The path read when that gives nothing.
    fallback: Option<Path>,
    /// Whether such an edge passes where no `compat:implied` applies.
    passes: bool,
    implied: Vec<Implied>,
    /// The vehicle's values.
    values: &'a [Term],
    /// What the rule's results say.
    message: Message,
}

struct Compiler<'a> {
    rules: &'a dyn DataGraph,
    vehicles: &'a dyn DataGraph,
    vehicle: &'a Term,
    g: Graph,
    reads: BTreeSet<String>,
    vehicle_reads: BTreeSet<String>,
    vehicle_values: Vec<(Term, Vec<Term>)>,
    /// How an unknown answer is read here.
    unknown: Unknown,
    /// See [`Compiled::open`].
    open: bool,
    /// The top-level rule being compiled.
    rule: Option<Term>,
    sources: HashMap<Term, Source>,
    messages: HashMap<Term, Message>,
    /// The vehicle values of every shape compiled so far, for a record to name its fields'.
    values: Vec<Term>,
    /// Read in place of the next rule's edge path, whose values alone are then compared: that of
    /// a `compat:value`, or the rule's `compat:fallbackPath`.
    edge: Option<Path>,
    /// Where the top-level rule reads the edge's value.
    edge_paths: Vec<Path>,
}

/// A path as a message shows it: in SPARQL syntax, each IRI by its local name
/// (`crosses/clearance`).
fn short_path(path: &Path) -> String {
    let sparql = path.to_sparql();
    let mut out = String::with_capacity(sparql.len());
    let mut rest = sparql.as_str();
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        out.push_str(local(&rest[start + 1..start + end]));
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    match out.strip_prefix('(').and_then(|o| o.strip_suffix(')')) {
        Some(inner) if !inner.contains(['(', ')']) => inner.to_owned(),
        _ => out,
    }
}

/// The part of an IRI after its last `#`, `/` or `:` (`osm:maxheight` for
/// `https://wiki.openstreetmap.org/wiki/Key:maxheight`), or the IRI when that is empty.
fn local(iri: &str) -> &str {
    match iri.rfind(['#', '/', ':']).map(|i| &iri[i + 1..]) {
        Some(l) if !l.is_empty() => l,
        _ => iri,
    }
}

/// A value as a message shows it: a number as the shortest decimal (`4.0` and `4` both
/// `4`, whatever form the store keeps), another literal's text, an IRI's local name.
fn short_value(t: &Term) -> String {
    match t {
        Term::Literal(l) if l.datatype() != oxigraph::model::vocab::xsd::STRING => {
            number(t).map_or_else(|| l.value().to_owned(), |n| n.to_string())
        }
        Term::Literal(l) => l.value().to_owned(),
        Term::NamedNode(n) => local(n.as_str()).to_owned(),
        t => t.to_string(),
    }
}

/// Values as a message lists them.
fn short_values(values: &[Term]) -> String {
    let v: Vec<String> = values.iter().map(short_value).collect();
    v.join(", ")
}

impl Compiler<'_> {
    /// Notes `shapes` as compiled from `rule` (under the top-level rule) with the vehicle's
    /// `values`, and gives each the rule's own `sh:message`, or else `message` (#951, #1055).
    fn source(&mut self, rule: &Term, shapes: &[Term], values: &[Term], message: Message) {
        let mut own = Vec::new();
        self.rules.objects(rule, sh::MESSAGE, &mut own);
        own.retain(|m| matches!(m, Term::Literal(_)));
        self.values.extend_from_slice(values);
        for shape in shapes {
            if let Some(rule) = &self.rule {
                self.sources.insert(
                    shape.clone(),
                    Source {
                        rule: rule.clone(),
                        vehicle_values: values.to_vec(),
                    },
                );
            }
            if own.is_empty() {
                add(
                    &mut self.g,
                    shape,
                    sh::MESSAGE,
                    Literal::from(message.text()),
                );
                self.messages.insert(shape.clone(), message.clone());
            } else {
                for m in &own {
                    add(&mut self.g, shape, sh::MESSAGE, m.clone());
                }
            }
        }
    }

    /// Adds the constraints of `rule` to the node shape `shape`; whether it is checked.
    fn rule(&mut self, rule: &Term, shape: &Term, depth: usize) -> Result<bool, ShaclError> {
        if depth > 8 {
            return Err(bad(rule, "records are nested too deep"));
        }
        let rules = self.rules;
        let required = |p: NamedNodeRef<'_>| {
            rules
                .object(rule, p)
                .ok_or_else(|| bad(rule, &format!("missing {p}")))
        };
        let stated = Path::parse(rules, &required(EDGE_PATH)?)?;
        let mut fallbacks = Vec::new();
        rules.objects(rule, FALLBACK_PATH, &mut fallbacks);
        let fallback = match fallbacks.as_slice() {
            [] => None,
            [path] => Some(Path::parse(rules, path)?),
            _ => return Err(bad(rule, "a rule has one compat:fallbackPath")),
        };
        // With a path in its place, only the values there are compared.
        let instead = self.edge.take();
        let values_only = instead.is_some();
        let (edge_path, fallback, implied) = match instead {
            Some(path) => (path, None, Vec::new()),
            None => (stated, fallback, Implied::of(rules, rule)?),
        };
        if depth == 0 && !values_only {
            self.edge_paths.push(edge_path.clone());
            self.edge_paths.extend(fallback.clone());
        }
        let kind = Kind::parse(&required(CONSTRAINT)?).ok_or_else(|| {
            bad(
                rule,
                "compat:constraint is one of sh:minInclusive, sh:minExclusive, sh:maxInclusive, sh:maxExclusive, sh:hasValue, sh:in",
            )
        })?;
        let missing = match rules.object(rule, WHEN_MISSING) {
            None => Missing::Pass,
            Some(t) if t.as_ref() == PASS.into() => Missing::Pass,
            Some(t) if t.as_ref() == FAIL.into() => Missing::Fail,
            Some(t) if t.as_ref() == UNKNOWN.into() => Missing::Unknown,
            Some(_) => {
                return Err(bad(
                    rule,
                    "compat:whenMissing is compat:Pass, compat:Fail or compat:Unknown",
                ));
            }
        };
        let fail_when_missing = missing == Missing::Fail
            || missing == Missing::Unknown && self.unknown == Unknown::Fail;
        edge_path.predicates(&mut self.reads);
        let mut fields = Vec::new();
        rules.objects(rule, FIELD, &mut fields);
        if !fields.is_empty() {
            let absent = Absent {
                edge_path: &edge_path,
                fallback,
                passes: !fail_when_missing,
                implied,
                values: &[],
                message: Message::default(),
            };
            return self.record(
                rule,
                shape,
                depth,
                kind,
                missing,
                values_only,
                absent,
                fields,
            );
        }

        let vehicle_path = Path::parse(rules, &required(VEHICLE_PATH)?)?;
        let mut none_values = Vec::new();
        rules.objects(rule, NONE_VALUE, &mut none_values);
        let factor = match rules.object(rule, FACTOR) {
            None => None,
            Some(f) => Some(number(&f).ok_or_else(|| bad(rule, "compat:factor is a number"))?),
        };
        let mut ranks = Vec::new();
        rules.objects(rule, RANK, &mut ranks);
        let ranks = ranks
            .iter()
            .map(|r| Path::parse(rules, r))
            .collect::<Result<Vec<_>, _>>()?;
        if !ranks.is_empty() && matches!(kind, Kind::HasValue | Kind::In) {
            return Err(bad(
                rule,
                "compat:rank goes with sh:minInclusive, sh:minExclusive, sh:maxInclusive or sh:maxExclusive",
            ));
        }
        let options = Choice::of(rules, rule, kind)?;
        vehicle_path.predicates(&mut self.vehicle_reads);
        for r in &ranks {
            r.predicates(&mut self.reads);
        }

        let mut values = vehicle_path.values(self.vehicles, self.vehicle);
        values.sort_by_cached_key(Term::to_string);
        if !values_only {
            self.vehicle_values.push((rule.clone(), values.clone()));
        }
        if values.is_empty() {
            return Ok(false);
        }
        let all_values = values.clone();
        let none = values.iter().any(|v| none_values.contains(v));
        values.retain(|v| !none_values.contains(v));
        // Only the none value: the vehicle runs only where the edge has no value.
        let only_none = values.is_empty();
        let Some((mut values, maybe)) = Choice::expand(&options, values) else {
            // Every edge passes: checked, with nothing to add to the shape.
            return Ok(true);
        };
        let missing_passes = none || !fail_when_missing;
        let missing = if none { Missing::Pass } else { missing };
        self.open |= missing == Missing::Unknown || !maybe.is_empty();
        let name = name(rules, rule, &vehicle_path, &edge_path);
        // What an edge without a value gets is said once: by `absent`, when there is a fallback
        // or something is implied.
        let elsewhere = values_only || fallback.is_some() || !implied.is_empty();
        let settled = missing_passes || elsewhere;
        let needs = Message::needs(&name, kind, &values, &maybe, factor, !ranks.is_empty())
            .missing(if elsewhere { Missing::Pass } else { missing });
        let absent = |message: &Message| Absent {
            edge_path: &edge_path,
            fallback,
            passes: missing_passes || values_only,
            implied,
            values: &all_values,
            message: message.clone(),
        };
        if self.unknown == Unknown::Pass {
            values.extend(maybe);
        }
        let mut made = Vec::new();
        let g = &mut self.g;

        let property = |g: &mut Graph| {
            let p = blank();
            let path = edge_path.write(g);
            add(g, &p, sh::PATH, path);
            if let Term::NamedNode(_) = rule {
                add(
                    g,
                    &p,
                    NamedNodeRef::new_unchecked("http://www.w3.org/2000/01/rdf-schema#seeAlso"),
                    rule.clone(),
                );
            }
            p
        };
        if only_none {
            let p = property(g);
            add(g, &p, sh::MAX_COUNT, Literal::from(0));
            add(g, shape, sh::PROPERTY, p.clone());
            let message = Message::absent(&name, &all_values);
            let absent = absent(&message);
            self.source(rule, &[p], &all_values, message);
            return self.absent(rule, shape, depth, kind, absent).map(|()| true);
        }
        if !ranks.is_empty() {
            let Some((accepted, rejected)) = ranked(rules, rule, &ranks, &values, kind, factor)?
            else {
                // None of the vehicle's values is ranked.
                return Ok(false);
            };
            let p = property(g);
            if missing_passes {
                // An unranked edge value passes like a missing one.
                let q = blank();
                let list = write_list(g, rejected);
                add(g, &q, sh::IN, list);
                add(g, &p, sh::NOT, q);
            } else {
                let list = write_list(g, accepted);
                add(g, &p, sh::IN, list);
                if !settled {
                    add(g, &p, sh::MIN_COUNT, Literal::from(1));
                }
            }
            add(g, shape, sh::PROPERTY, p.clone());
            let absent = absent(&needs);
            self.source(rule, &[p], &all_values, needs);
            return self.absent(rule, shape, depth, kind, absent).map(|()| true);
        }
        match kind {
            Kind::MinInclusive | Kind::MinExclusive | Kind::MaxInclusive | Kind::MaxExclusive => {
                let mut best: Option<(f64, &Term)> = None;
                for v in &values {
                    let n = number(v).ok_or_else(|| {
                        bad(rule, &format!("the vehicle's value {v} is not a number"))
                    })? * factor.unwrap_or(1.0);
                    let better = match (best, kind) {
                        (None, _) => true,
                        (Some((b, _)), Kind::MinInclusive | Kind::MinExclusive) => n > b,
                        (Some((b, _)), _) => n < b,
                    };
                    if better {
                        best = Some((n, v));
                    }
                }
                let Some((n, original)) = best else {
                    return Ok(false);
                };
                let bound: Term = match factor {
                    None => original.clone(),
                    Some(_) => Literal::from(n).into(),
                };
                let p = property(g);
                add(g, &p, kind.component(), bound);
                if !settled {
                    add(g, &p, sh::MIN_COUNT, Literal::from(1));
                }
                add(g, shape, sh::PROPERTY, p.clone());
                made.push(p);
            }
            Kind::In => {
                let p = property(g);
                let list = write_list(g, values);
                add(g, &p, sh::IN, list);
                if !settled {
                    add(g, &p, sh::MIN_COUNT, Literal::from(1));
                }
                add(g, shape, sh::PROPERTY, p.clone());
                made.push(p);
            }
            Kind::HasValue => {
                let has = property(g);
                if let [v] = values.as_slice() {
                    add(g, &has, sh::HAS_VALUE, v.clone());
                } else {
                    let q = blank();
                    let list = write_list(g, values);
                    add(g, &q, sh::IN, list);
                    add(g, &has, sh::QUALIFIED_VALUE_SHAPE, q);
                    add(g, &has, sh::QUALIFIED_MIN_COUNT, Literal::from(1));
                }
                if settled {
                    let absent = property(g);
                    add(g, &absent, sh::MAX_COUNT, Literal::from(0));
                    let either = write_list(g, vec![absent.clone(), has.clone()]);
                    add(g, shape, sh::OR, either);
                    made.push(absent);
                } else {
                    add(g, shape, sh::PROPERTY, has.clone());
                }
                made.push(has);
            }
        }
        let absent = absent(&needs);
        self.source(rule, &made, &all_values, needs);
        self.absent(rule, shape, depth, kind, absent).map(|()| true)
    }

    /// Adds to the node shape `shape` what `rule` says of an edge without a value, where it has a
    /// fallback or something is implied. The fallback (#943) is an `sh:or` of the rule on that
    /// path and an edge with its own value. Then (#979) one `sh:or` per `compat:implied` that fails the vehicle,
    /// which an edge it applies to does not pass, and, where a missing value fails, one that
    /// only an edge with a `compat:implied` passes. Every other edge passes them all, so an
    /// edge fails at most one of the two kinds, whose message says why.
    fn absent(
        &mut self,
        rule: &Term,
        shape: &Term,
        depth: usize,
        kind: Kind,
        absent: Absent<'_>,
    ) -> Result<(), ShaclError> {
        let Absent {
            edge_path,
            fallback,
            passes,
            implied,
            values,
            message,
        } = absent;
        let has = |g: &mut Graph, path: &Path| {
            let p = blank();
            let path = path.write(g);
            add(g, &p, sh::PATH, path);
            add(g, &p, sh::MIN_COUNT, Literal::from(1));
            p
        };
        if let Some(path) = &fallback {
            let there = blank();
            self.edge = Some(path.clone());
            self.rule(rule, &there, depth)?;
            let g = &mut self.g;
            // First, for a result to be about its value.
            let either = vec![there, has(g, edge_path)];
            let either = write_list(g, either);
            add(g, shape, sh::OR, either);
        }
        // Those that pass whatever else applies, those that pass, and those that fail.
        let (mut settle, mut fit, mut fail) = (Vec::new(), Vec::new(), Vec::new());
        for i in implied {
            self.copy_shape(rule, &i.when)?;
            if i.values.is_empty() {
                settle.push(i.when);
            } else if self.compares(rule, &i.values)? {
                // With sh:hasValue one of the edge's values is enough.
                if kind == Kind::HasValue {
                    settle.push(i.when);
                } else {
                    fit.push(i.when);
                }
            } else {
                fail.push(i);
            }
        }
        let mut checks = Vec::new();
        let some = fallback.is_some() || !(settle.is_empty() && fit.is_empty() && fail.is_empty());
        if !passes && some {
            let applies = fit.iter().chain(fail.iter().map(|i| &i.when)).cloned();
            checks.push((
                applies.collect(),
                message.clone().missing(self.lacking(rule)),
            ));
        }
        for i in &fail {
            let g = &mut self.g;
            let other = blank();
            add(g, &other, sh::NOT, i.when.clone());
            checks.push((vec![other], message.clone().implied(&i.values)));
        }
        for (passing, message) in checks {
            let g = &mut self.g;
            let own = has(g, edge_path);
            let mut any: Vec<Term> = vec![own.clone()];
            any.extend(fallback.iter().map(|path| has(g, path)));
            any.extend(settle.iter().cloned());
            any.extend::<Vec<Term>>(passing);
            let any = write_list(g, any);
            add(g, shape, sh::OR, any);
            self.source(rule, &[own], values, message);
        }
        Ok(())
    }

    /// What the message of a rule says of an edge without a value that does not pass.
    fn lacking(&self, rule: &Term) -> Missing {
        match self.rules.object(rule, WHEN_MISSING) {
            Some(t) if t.as_ref() == UNKNOWN.into() => Missing::Unknown,
            _ => Missing::Fail,
        }
    }

    /// Whether an edge with `values` passes `rule`: the rule, compiled as it is for the edges,
    /// is checked on a node that has them.
    fn compares(&self, rule: &Term, values: &[Term]) -> Result<bool, ShaclError> {
        if self.rules.has_object(rule, FIELD) {
            return Err(bad(
                rule,
                "a compat:implied of a rule with compat:field has no compat:value",
            ));
        }
        let has = NamedNode::from(VALUE);
        let mut c = Compiler {
            rules: self.rules,
            vehicles: self.vehicles,
            vehicle: self.vehicle,
            g: Graph::new(),
            reads: BTreeSet::new(),
            vehicle_reads: BTreeSet::new(),
            vehicle_values: Vec::new(),
            unknown: self.unknown,
            open: false,
            rule: None,
            sources: HashMap::new(),
            messages: HashMap::new(),
            values: Vec::new(),
            edge: Some(Path::Predicate(has.clone())),
            edge_paths: Vec::new(),
        };
        let (shape, edge) = (blank(), blank());
        add(&mut c.g, &shape, rdf::TYPE, sh::NODE_SHAPE.into_owned());
        c.rule(rule, &shape, 0)?;
        let mut data = Graph::new();
        for v in values {
            add(&mut data, &edge, has.as_ref(), v.clone());
        }
        let shapes = Shapes::compile_with(&c.g, std::slice::from_ref(&shape))?;
        let Some(id) = shapes.shape(&shape) else {
            unreachable!("compiled just now")
        };
        Ok(Validator::new(&shapes, &data).conforms_to(&edge, id))
    }

    /// Copies the shape `node` of the rules graph, with the shapes and lists it refers to, into
    /// the compiled graph, which then says all that is checked. Its targets are left out: it is
    /// for the edges.
    fn copy_shape(&mut self, rule: &Term, node: &Term) -> Result<(), ShaclError> {
        let mut todo = vec![(node.clone(), false)];
        let mut seen = BTreeSet::new();
        while let Some((at, list_of_shapes)) = todo.pop() {
            if !seen.insert(at.to_string()) {
                continue;
            }
            let mut out = Vec::new();
            if !matches!(at, Term::Literal(_)) {
                self.rules.outgoing(&at, &mut out);
            }
            if out.is_empty() && at == *node {
                return Err(bad(
                    rule,
                    &format!("compat:when {node} is not a shape of the rules graph"),
                ));
            }
            for (p, o) in out {
                let p = p.as_ref();
                if p == sh::SPARQL || p == sh::RULE {
                    return Err(bad(
                        rule,
                        "compat:when is a SHACL Core shape, without SPARQL",
                    ));
                }
                if [
                    sh::TARGET,
                    sh::TARGET_NODE,
                    sh::TARGET_CLASS,
                    sh::TARGET_SUBJECTS_OF,
                    sh::TARGET_OBJECTS_OF,
                    sh::TARGET_WHERE,
                ]
                .contains(&p)
                {
                    continue;
                }
                let shapes =
                    [sh::AND, sh::OR, sh::XONE].contains(&p) || list_of_shapes && p == rdf::REST;
                let is_shape = list_of_shapes && p == rdf::FIRST
                    || [
                        sh::NODE,
                        sh::PROPERTY,
                        sh::NOT,
                        sh::QUALIFIED_VALUE_SHAPE,
                        sh::SOME_VALUE,
                        sh::MEMBER_SHAPE,
                        sh::REIFIER_SHAPE,
                    ]
                    .contains(&p);
                if matches!(o, Term::BlankNode(_)) || is_shape || shapes {
                    todo.push((o.clone(), shapes));
                }
                add(&mut self.g, &at, p, o);
            }
        }
        Ok(())
    }

    /// A rule with `compat:field` sub-rules, over the records `edge_path` reaches.
    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        rule: &Term,
        shape: &Term,
        depth: usize,
        kind: Kind,
        missing: Missing,
        values_only: bool,
        absent: Absent<'_>,
        mut fields: Vec<Term>,
    ) -> Result<bool, ShaclError> {
        if !matches!(kind, Kind::HasValue | Kind::In) {
            return Err(bad(
                rule,
                "a rule with compat:field has compat:constraint sh:hasValue (one record passes) or sh:in (every record does)",
            ));
        }
        fields.sort_by_key(|t| t.to_string());
        let mut selects = Vec::new();
        self.rules.objects(rule, SELECT_BY, &mut selects);
        selects.sort_by_key(|t| t.to_string());
        // The fields, then the selections, each into a node shape for one record.
        let passes = blank();
        let mut any = false;
        let mark = self.values.len();
        for f in &fields {
            any |= self.rule(f, &passes, depth + 1)?;
        }
        let mut values = self.values[mark..].to_vec();
        values.sort_by_key(|t| t.to_string());
        values.dedup();
        if !any {
            return Ok(false);
        }
        let applies = if kind == Kind::HasValue {
            passes.clone()
        } else {
            blank()
        };
        self.open |= missing == Missing::Unknown;
        let mut selected = false;
        // Under sh:in a record that is not selected passes: it is the selection that has to
        // fail for the record to pass.
        let unknown = self.unknown;
        if kind == Kind::In {
            self.unknown = unknown.other();
        }
        for s in &selects {
            selected |= self.rule(s, &applies, depth + 1)?;
        }
        self.unknown = unknown;
        let message = Message::record(
            label(self.rules, rule).as_deref(),
            kind,
            absent.edge_path,
            &values,
        );
        let settled =
            absent.passes || values_only || absent.fallback.is_some() || !absent.implied.is_empty();
        let edge_path = absent.edge_path;
        let absent = Absent {
            passes: absent.passes || values_only,
            values: &values,
            message: message.clone(),
            ..absent
        };
        let mut made = Vec::new();
        let g = &mut self.g;
        let p = blank();
        made.push(p.clone());
        let path = edge_path.write(g);
        add(g, &p, sh::PATH, path);
        if let Term::NamedNode(_) = rule {
            add(
                g,
                &p,
                NamedNodeRef::new_unchecked("http://www.w3.org/2000/01/rdf-schema#seeAlso"),
                rule.clone(),
            );
        }
        if kind == Kind::HasValue {
            // One record passes (and applies).
            add(g, &p, sh::QUALIFIED_VALUE_SHAPE, passes);
            add(g, &p, sh::QUALIFIED_MIN_COUNT, Literal::from(1));
            if !settled {
                add(g, shape, sh::PROPERTY, p);
            } else {
                let absent = blank();
                let path = edge_path.write(g);
                add(g, &absent, sh::PATH, path);
                add(g, &absent, sh::MAX_COUNT, Literal::from(0));
                made.push(absent.clone());
                let either = write_list(g, vec![absent, p]);
                add(g, shape, sh::OR, either);
            }
        } else {
            // Every record that applies passes.
            let each = if selected {
                let not_applies = blank();
                add(g, &not_applies, sh::NOT, applies);
                let either = write_list(g, vec![not_applies, passes]);
                let each = blank();
                add(g, &each, sh::OR, either);
                each
            } else {
                passes
            };
            add(g, &p, sh::NODE, each);
            if !settled {
                add(g, &p, sh::MIN_COUNT, Literal::from(1));
            }
            add(g, shape, sh::PROPERTY, p);
        }
        self.source(rule, &made, &values, message);
        self.absent(rule, shape, depth, kind, absent).map(|()| true)
    }
}

/// What a rule is called in a message: its `rdfs:label`, or else its paths (`height /
/// maxheight`, one path when they read the same).
fn name(rules: &dyn DataGraph, rule: &Term, vehicle: &Path, edge: &Path) -> String {
    label(rules, rule).unwrap_or_else(|| {
        let (v, e) = (short_path(vehicle), short_path(edge));
        if v == e { v } else { format!("{v} / {e}") }
    })
}

/// A rule's `rdfs:label`: in English, or else without a language, when it has several.
fn label(rules: &dyn DataGraph, rule: &Term) -> Option<String> {
    let mut labels = Vec::new();
    rules.objects(
        rule,
        NamedNodeRef::new_unchecked("http://www.w3.org/2000/01/rdf-schema#label"),
        &mut labels,
    );
    let lang = |t: &Term| match t {
        Term::Literal(l) => match l.language() {
            Some(lang) if lang.eq_ignore_ascii_case("en") => Some(0),
            None => Some(1),
            Some(_) => Some(2),
        },
        _ => None,
    };
    labels.sort_by_key(|t| (lang(t), t.to_string()));
    match labels.into_iter().find(|t| lang(t).is_some()) {
        Some(Term::Literal(l)) => Some(l.value().to_owned()),
        _ => None,
    }
}

/// What an `sh:message` of a compiled rule says: `Nominal track gauge: the vehicle needs
/// 1435`, and with the edge's value `, the edge has 1668` (#1055).
#[derive(Debug, Clone, Default)]
struct Message {
    /// Up to the edge's value.
    text: String,
    /// Whether the edge's value follows (not for a record, which is a node).
    with_edge: bool,
    /// What an edge without a value gets.
    missing: Missing,
    /// What a missing value counts as here (`compat:implied`).
    implied: Option<String>,
}

impl Message {
    /// `height: the vehicle needs at least 4`: what the vehicle needs of the edge.
    fn needs(
        name: &str,
        kind: Kind,
        values: &[Term],
        maybe: &[Term],
        factor: Option<f64>,
        ranked: bool,
    ) -> Self {
        let mut listed: Vec<String> = values.iter().map(short_value).collect();
        listed.extend(maybe.iter().map(|t| format!("{} (maybe)", short_value(t))));
        let several = listed.len() > 1;
        let mut v = listed.join(", ");
        if let Some(f) = factor {
            v = format!("{v} × {f}");
        }
        let needs = match kind {
            Kind::MinInclusive => format!("at least {v}"),
            Kind::MinExclusive => format!("more than {v}"),
            Kind::MaxInclusive => format!("at most {v}"),
            Kind::MaxExclusive => format!("less than {v}"),
            Kind::HasValue if several => format!("one of {v}"),
            Kind::HasValue => v,
            Kind::In => format!("only values among {v}"),
        };
        Self {
            text: format!(
                "{name}: the vehicle needs {needs}{}",
                if ranked { " by rank" } else { "" }
            ),
            with_edge: true,
            missing: Missing::Pass,
            implied: None,
        }
    }

    fn missing(mut self, missing: Missing) -> Self {
        self.missing = missing;
        self
    }

    /// Of an edge without a value that counts as having `values`.
    fn implied(mut self, values: &[Term]) -> Self {
        self.implied = Some(short_values(values));
        self
    }

    /// A vehicle that runs only where the edge has no value.
    fn absent(name: &str, values: &[Term]) -> Self {
        Self {
            text: format!(
                "{name}: the vehicle needs none (it has {})",
                short_values(values)
            ),
            with_edge: true,
            missing: Missing::Pass,
            implied: None,
        }
    }

    /// A rule over the edge's records.
    fn record(name: Option<&str>, kind: Kind, edge: &Path, values: &[Term]) -> Self {
        let mut text = format!(
            "{}{} {} record passes",
            name.map_or_else(String::new, |n| format!("{n}: ")),
            if kind == Kind::HasValue {
                "no"
            } else {
                "not every"
            },
            short_path(edge)
        );
        if !values.is_empty() {
            text.push_str(&format!(" for the vehicle's {}", short_values(values)));
        }
        Self {
            text,
            with_edge: false,
            missing: Missing::Pass,
            implied: None,
        }
    }

    /// The message without the edge's value, as the shape's `sh:message`.
    fn text(&self) -> String {
        if let Some(v) = &self.implied {
            return format!("{}; an edge without a value counts as {v} here", self.text);
        }
        match self.missing {
            Missing::Pass => self.text.clone(),
            Missing::Fail => format!("{}; an edge without a value fails", self.text),
            Missing::Unknown => format!("{}; an edge without a value is unknown", self.text),
        }
    }

    /// The message with the edge's value, or that it has none.
    fn with_edge(&self, edge: Option<&Term>) -> String {
        if !self.with_edge {
            return self.text();
        }
        match edge {
            Some(e) => format!("{}, the edge has {}", self.text, short_value(e)),
            None => match &self.implied {
                Some(v) => format!("{}, the edge has none, which counts as {v}", self.text),
                None => format!("{}, the edge has none", self.text),
            },
        }
    }
}

/// The ranks of `node` through `ranks` (every number of each), if it has one for each.
fn ranks_of(rules: &dyn DataGraph, ranks: &[Path], node: &Term) -> Option<Vec<Vec<f64>>> {
    ranks
        .iter()
        .map(|r| {
            let n: Vec<f64> = r.values(rules, node).iter().filter_map(number).collect();
            (!n.is_empty()).then_some(n)
        })
        .collect()
}

/// Categories accepted and rejected.
type Split = (Vec<Term>, Vec<Term>);

/// The ranked categories of the rules graph accepted for the vehicle's `values`, and those
/// rejected; `None` when no vehicle value is ranked.
fn ranked(
    rules: &dyn DataGraph,
    rule: &Term,
    ranks: &[Path],
    values: &[Term],
    kind: Kind,
    factor: Option<f64>,
) -> Result<Option<Split>, ShaclError> {
    let mut wanted = Vec::new();
    for v in values {
        if let Some(n) = number(v) {
            if ranks.len() != 1 {
                return Err(bad(
                    rule,
                    &format!(
                        "the vehicle's value {v} is a number, which needs a single compat:rank"
                    ),
                ));
            }
            wanted.push(vec![vec![n * factor.unwrap_or(1.0)]]);
        } else if let Some(r) = ranks_of(rules, ranks, v) {
            wanted.push(r);
        }
    }
    if wanted.is_empty() {
        return Ok(None);
    }
    // The categories: subjects of the predicates the ranks read.
    let mut preds = BTreeSet::new();
    for r in ranks {
        r.predicates(&mut preds);
    }
    let mut pairs = Vec::new();
    for p in &preds {
        rules.with_predicate(NamedNodeRef::new_unchecked(p), &mut pairs);
    }
    let mut candidates: Vec<Term> = pairs.into_iter().map(|(s, _)| s).collect();
    candidates.sort_by_key(|t| t.to_string());
    candidates.dedup();
    let (mut accepted, mut rejected) = (Vec::new(), Vec::new());
    for c in candidates {
        let Some(have) = ranks_of(rules, ranks, &c) else {
            continue;
        };
        let ok = wanted.iter().any(|want| {
            have.iter().zip(want).all(|(edge, vehicle)| {
                edge.iter()
                    .all(|e| vehicle.iter().all(|v| kind.admits(*e, *v)))
            })
        });
        if ok {
            accepted.push(c);
        } else {
            rejected.push(c);
        }
    }
    Ok(Some((accepted, rejected)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Shapes, Validator};
    use oxigraph::io::{RdfFormat, RdfParser};

    fn graph(ttl: &str) -> Graph {
        let mut g = Graph::new();
        let ttl = format!(
            "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://example.com/> .
             @prefix compat: <http://w3id.org/tripletrail/compat#> .\n{ttl}"
        );
        for q in RdfParser::from_format(RdfFormat::Turtle).for_slice(ttl.as_bytes()) {
            g.insert(&q.unwrap().into());
        }
        g
    }

    fn ex(local: &str) -> Term {
        NamedNode::new_unchecked(format!("http://example.com/{local}")).into()
    }

    /// Line categories ranked by axle load and mass per metre (a partial order: B2 and C2
    /// differ in both directions from each other's neighbours), a numeric axle load rule, and
    /// a record rule over load capabilities (category, speed).
    const RULES: &str = r#"
        ex:A  ex:axle 16 ; ex:metre 5.0 .   ex:B1 ex:axle 18 ; ex:metre 5.0 .
        ex:B2 ex:axle 18 ; ex:metre 6.4 .   ex:C2 ex:axle 20 ; ex:metre 6.4 .
        ex:D2 ex:axle 22.5 ; ex:metre 6.4 . ex:D4 ex:axle 22.5 ; ex:metre 8.0 .
        ex:category a compat:Rule ; compat:vehiclePath ex:category ; compat:edgePath ex:category ;
            compat:constraint sh:minInclusive ; compat:rank ex:axle, ex:metre .
        ex:strict a compat:Rule ; compat:vehiclePath ex:strictCategory ;
            compat:edgePath ex:category ; compat:constraint sh:minInclusive ;
            compat:rank ex:axle, ex:metre ; compat:whenMissing compat:Fail .
        ex:axleKg a compat:Rule ; compat:vehiclePath ex:axleKg ; compat:edgePath ex:category ;
            compat:constraint sh:minInclusive ; compat:rank ex:axle ; compat:factor 0.001 .
        ex:load a compat:Rule ; compat:edgePath ex:load ; compat:constraint sh:hasValue ;
            compat:field [ compat:vehiclePath ex:loadCategory ; compat:edgePath ex:cat ;
                           compat:constraint sh:minInclusive ; compat:rank ex:axle, ex:metre ] ;
            compat:selectBy [ compat:vehiclePath ex:speed ; compat:edgePath ex:speed ;
                              compat:constraint sh:minInclusive ] .
        ex:everyLoad a compat:Rule ; compat:edgePath ex:load ; compat:constraint sh:in ;
            compat:field [ compat:vehiclePath ex:everyCategory ; compat:edgePath ex:cat ;
                           compat:constraint sh:minInclusive ; compat:rank ex:axle, ex:metre ] ;
            compat:selectBy [ compat:vehiclePath ex:speed ; compat:edgePath ex:speed ;
                              compat:constraint sh:minInclusive ] .
    "#;

    const DATA: &str = r#"
        ex:vB1 ex:category ex:B1 .         ex:vC2 ex:category ex:C2 .
        ex:vD4 ex:category ex:D4 .         ex:vB2orD2 ex:category ex:B2, ex:D2 .
        ex:vRA ex:category ex:RA5 .        ex:sD2 ex:strictCategory ex:D2 .
        ex:kg19 ex:axleKg 19000 .
        ex:lD4 ex:loadCategory ex:D4 .     ex:lD4fast ex:loadCategory ex:D4 ; ex:speed 120 .
        ex:fast ex:speed 120 .             ex:eC2fast ex:everyCategory ex:C2 ; ex:speed 120 .
        ex:tA ex:category ex:A .   ex:tB2 ex:category ex:B2 .   ex:tC2 ex:category ex:C2 .
        ex:tD2 ex:category ex:D2 . ex:tD4 ex:category ex:D4 .   ex:tRA ex:category ex:RA5 .
        ex:tNone ex:other 1 .
        ex:tLoad ex:load [ ex:cat ex:D4 ; ex:speed 100 ] , [ ex:cat ex:C2 ; ex:speed 120 ] .
        ex:tLoadAny ex:load [ ex:cat ex:D4 ] .
    "#;

    fn conforms(vehicle: &str, edges: &[&str]) -> Vec<bool> {
        let (rules, data) = (graph(RULES), graph(DATA));
        let c = compile(&rules, &data, &ex(vehicle), None).unwrap();
        let s = Shapes::compile_with(&c.graph, std::slice::from_ref(&c.shape)).unwrap();
        let id = s.shape(&c.shape).unwrap();
        let v = Validator::new(&s, &data);
        edges.iter().map(|e| v.conforms_to(&ex(e), id)).collect()
    }

    const TRACKS: [&str; 7] = ["tA", "tB2", "tC2", "tD2", "tD4", "tRA", "tNone"];

    #[test]
    fn ordered_categories() {
        // B1: everything from B1 up in both ranks (not A), unranked and missing pass.
        assert_eq!(
            conforms("vB1", &TRACKS),
            [false, true, true, true, true, true, true]
        );
        // C2: not B2 (lower axle load) nor A; D2 and D4 are at least C2 in both ranks.
        assert_eq!(
            conforms("vC2", &TRACKS),
            [false, false, true, true, true, true, true]
        );
        // D4: only D4.
        assert_eq!(
            conforms("vD4", &TRACKS),
            [false, false, false, false, true, true, true]
        );
        // B2 or D2: any category at least one of them (C2 is above B2, not D2).
        assert_eq!(
            conforms("vB2orD2", &TRACKS),
            [false, true, true, true, true, true, true]
        );
        // An unranked vehicle category: the rule is not checked.
        let (rules, data) = (graph(RULES), graph(DATA));
        let c = compile(&rules, &data, &ex("vRA"), None).unwrap();
        assert_eq!((c.checked, c.skipped), (0, 5));
        // With compat:Fail, the accepted list: unranked and missing fail.
        assert_eq!(
            conforms("sD2", &TRACKS),
            [false, false, false, true, true, false, false]
        );
        // A number against one rank: 19 t needs 20 t (C2) and up.
        assert_eq!(
            conforms("kg19", &TRACKS),
            [false, false, true, true, true, true, true]
        );
    }

    #[test]
    fn records() {
        let tracks = ["tLoad", "tLoadAny", "tC2", "tNone"];
        // D4 at any speed: tLoad's D4 record; tLoadAny; no records passes.
        assert_eq!(conforms("lD4", &tracks), [true, true, true, true]);
        // D4 at 120: of tLoad's records only the C2 one applies at 120, so tLoad fails; a
        // record without a speed applies at any speed (tLoadAny).
        assert_eq!(conforms("lD4fast", &tracks), [false, true, true, true]);
        // A speed alone: not checked.
        let (rules, data) = (graph(RULES), graph(DATA));
        let c = compile(&rules, &data, &ex("fast"), None).unwrap();
        assert_eq!(c.checked, 0);
        // Every record at 120 or more is at least C2.
        assert_eq!(conforms("eC2fast", &tracks), [true, true, true, true]);
    }

    #[test]
    fn bad_rank_rules() {
        let rules = graph(
            "ex:r compat:vehiclePath ex:a ; compat:edgePath ex:b ; compat:constraint sh:hasValue ;
             compat:rank ex:x .",
        );
        assert!(compile(&rules, &graph("ex:v ex:a ex:c ."), &ex("v"), None).is_err());
        let rules = graph(
            "ex:r compat:vehiclePath ex:a ; compat:edgePath ex:b ; compat:constraint sh:minInclusive ;
             compat:rank ex:x, ex:y .",
        );
        assert!(compile(&rules, &graph("ex:v ex:a 3 ."), &ex("v"), None).is_err());
        let rules = graph(
            "ex:r compat:edgePath ex:b ; compat:constraint sh:minInclusive ;
             compat:field [ compat:vehiclePath ex:a ; compat:edgePath ex:c ; compat:constraint sh:in ] .",
        );
        assert!(compile(&rules, &graph("ex:v ex:a ex:c ."), &ex("v"), None).is_err());
    }
}
