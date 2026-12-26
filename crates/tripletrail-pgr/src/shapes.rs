//! `tt:shapes` and `tt:vehicle`: SHACL shapes as an edge filter.
//!
//! Each edge's focus node (`?id`, or the column `tt:focus` names) is validated against the
//! shapes of a named graph, or against the shapes a vehicle's compatibility rules compile to,
//! reading the store's data; edges whose focus node does not conform are left out of the
//! search. When the shapes graph has SHACL-AF rules, they run first, in memory, and validation
//! sees the store's data plus what they infer. Nothing here knows a data model: the shapes and
//! rules do.

use crate::network::{Filter, FilterReads, Grades, Network, RuleResult, RuleResults};
use crate::request::{PgrFunction, Request};
use crate::service::PgrError;
use crate::tables::{Row, Rows, go_on};
use oxigraph::model::{Graph, GraphNameRef, Literal, NamedNode, NamedOrBlankNode, Term, Triple};
use oxigraph::sparql::SparqlEvaluator;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use tripletrail_routing::Crossed;
use tripletrail_routing::cancel::{self, Control};
use tripletrail_shacl::compat::Unknown;
use tripletrail_shacl::{
    DataGraph, Edited, Inference, Inferred, Path, ShapeId, Shapes, StoreGraph, Union,
    ValidationResult, Validator, compat,
};
use tripletrail_store::Dataset;

/// From this many focus nodes on, validation runs on the query pool.
const PARALLEL_FROM: usize = 2048;
/// Focus nodes validated per lock of the store's dictionary.
const BATCH: usize = 4096;

/// Makes the evaluators SHACL-SPARQL queries run on (with the engine's functions).
pub(crate) type Evaluator = dyn Fn() -> SparqlEvaluator + Send + Sync;

fn shacl(e: tripletrail_shacl::ShaclError) -> PgrError {
    match e {
        tripletrail_shacl::ShaclError::Cancelled => PgrError::Cancelled,
        e => PgrError::Request(e.to_string()),
    }
}

/// Shapes to check every focus node against: those named (all of them), or else those whose
/// targets include it.
struct Check {
    shapes: Shapes,
    named: Vec<ShapeId>,
    /// Whether the shapes are a vehicle's compiled rules ([`Checks::compiled`]).
    rules: bool,
    /// The shapes graph (`$shapesGraph` in SHACL-SPARQL), for shapes read from the store.
    graph: Option<(NamedNode, StoreGraph)>,
}

impl Check {
    /// The check of a vehicle's compiled rules.
    fn of_rules(compiled: &compat::Compiled) -> Result<Self, PgrError> {
        let shapes = Shapes::compile_with(&compiled.graph, std::slice::from_ref(&compiled.shape))
            .map_err(shacl)?;
        let Some(shape) = shapes.shape(&compiled.shape) else {
            return Err(PgrError::Request(format!(
                "the shape {} did not compile",
                compiled.shape
            )));
        };
        Ok(Self {
            shapes,
            named: vec![shape],
            rules: true,
            graph: None,
        })
    }

    fn validator<'a>(&'a self, data: &'a dyn DataGraph, ev: &'a Ev<'a>) -> Validator<'a> {
        let v = Validator::new(&self.shapes, data).with_evaluator(ev);
        match &self.graph {
            Some((name, g)) => v.with_shapes_graph(name, g),
            None => v,
        }
    }

    fn prefetch(&self, v: &Validator<'_>, foci: &[&Term]) {
        if self.named.is_empty() {
            v.prefetch(foci);
        } else {
            for &s in &self.named {
                v.prefetch_for(s, foci);
            }
        }
    }

    /// Why `focus` fails the check, as the report validator gives it.
    fn report<'a>(
        &'a self,
        v: &Validator<'a>,
        focus: &Term,
        emit: &mut dyn FnMut(ValidationResult<'a>),
    ) {
        if self.named.is_empty() {
            for &s in v.targeted() {
                if v.is_target(focus, s) {
                    v.report_focus(focus, s, emit);
                }
            }
        } else {
            for &s in &self.named {
                v.report_focus(focus, s, emit);
            }
        }
    }

    fn conforms(&self, v: &Validator<'_>, focus: &Term) -> bool {
        if self.named.is_empty() {
            v.conforms(focus)
        } else {
            self.named.iter().all(|&s| v.conforms_to(focus, s))
        }
    }
}

/// An [`tripletrail_shacl::Evaluator`] from the service's evaluator factory, which stops with
/// the algorithms of the thread that made it, on every thread it is used from.
struct Ev<'a> {
    evaluator: &'a Evaluator,
    control: Option<Control>,
}

impl<'a> Ev<'a> {
    fn new(evaluator: &'a Evaluator) -> Self {
        Self {
            evaluator,
            control: cancel::current(),
        }
    }
}

impl tripletrail_shacl::Evaluator for Ev<'_> {
    fn evaluator(&self) -> SparqlEvaluator {
        (self.evaluator)()
    }

    fn is_cancelled(&self) -> bool {
        self.control.as_ref().is_some_and(Control::says_stop)
    }
}

/// The key of the filter a request asks for, if any (the network caches filtered graphs by
/// it), with the vehicle's rules compiled to make it.
///
/// A vehicle is in the key by the values its rules compare, not by its name (#942): vehicles
/// with the same values share a filter, and a write that changes them asks for another. The
/// rules are therefore compiled for every request, in well under a millisecond. With
/// `tt:shapes`, whose rules may infer values for the vehicle, its name is in the key too, and
/// the rules are compiled again on what they infer.
pub(crate) fn filter_key(
    store: &Dataset,
    union: bool,
    request: &Request,
) -> Result<Option<(String, Option<compat::Compiled>)>, PgrError> {
    if request.shapes.is_none() && request.vehicle.is_none() {
        return Ok(request.constraint.clone().map(|c| (c, None)));
    }
    let compiled = match &request.rules {
        Some(rules) => {
            let data = data_graph(store, union, request);
            Some(compile_rules(
                store,
                request,
                rules,
                &data,
                &Inferred::new(),
                request.unknown,
                request.chosen_rules().as_deref(),
            )?)
        }
        None => None,
    };
    // A vehicle without a name is a new node in every request: what is given says it all.
    let vehicle = request.vehicle.as_ref().filter(|v| v.is_named_node());
    let named = request.shapes.as_ref().map(|_| (vehicle, &request.given));
    let key = format!(
        "{:?}\u{0}{:?}\u{0}{:?}\u{0}{:?}\u{0}{:?}\u{0}{:?}\u{0}{:?}\u{0}{:?}\u{0}{:?}\u{0}{:?}\u{0}{:?}",
        request.constraint,
        request.shapes.as_ref().map(NamedNode::as_str),
        request
            .shape_nodes
            .iter()
            .map(NamedNode::as_str)
            .collect::<Vec<_>>(),
        request.focus,
        named,
        request.rules.as_ref().map(NamedNode::as_str),
        request.data_graph.as_ref().map(NamedNode::as_str),
        request.chosen,
        compiled.as_ref().map(|c| &c.vehicle_values),
        // Rules that always tell give the same filter either way.
        compiled
            .as_ref()
            .filter(|c| c.open)
            .map(|_| request.unknown),
        // Whether what each rule says is kept with the filter (#944).
        request.graded(),
    );
    let reusable = compiled.filter(|_| request.shapes.is_none());
    Ok(Some((key, reusable)))
}

/// The rules of graph `rules` compiled for the request's vehicle: its values are those of
/// `data`, of `inferred` and of the rules graph, and a property the query gives replaces its
/// values there (#942). `chosen`: only those rules.
fn compile_rules(
    store: &Dataset,
    request: &Request,
    rules: &NamedNode,
    data: &StoreGraph,
    inferred: &Inferred,
    unknown: Unknown,
    chosen: Option<&[Term]>,
) -> Result<compat::Compiled, PgrError> {
    let Some(vehicle) = &request.vehicle else {
        unreachable!("checked by Request::parse")
    };
    let rules_graph = StoreGraph::new(store, rules.as_ref().into());
    let stored = Union(vec![data, inferred, &rules_graph]);
    let root = (request.function == PgrFunction::CompatibilityShapes)
        .then(|| request.shape_nodes.first().cloned())
        .flatten();
    if request.given.is_empty() {
        return compat::compile_with(&rules_graph, &stored, vehicle, root, unknown, chosen)
            .map_err(shacl);
    }
    let subject: NamedOrBlankNode = match vehicle {
        Term::NamedNode(n) => n.clone().into(),
        Term::BlankNode(b) => b.clone().into(),
        _ => unreachable!("checked by Request::give"),
    };
    let mut replaced = Vec::new();
    let mut given = Graph::new();
    for (p, value) in &request.given {
        let mut old = Vec::new();
        stored.objects(vehicle, p.as_ref(), &mut old);
        replaced.extend(old.into_iter().map(|o| (vehicle.clone(), p.clone(), o)));
        given.insert(&Triple::new(subject.clone(), p.clone(), value.clone()));
    }
    let vehicles = Edited::new(&stored, replaced, given);
    compat::compile_with(&rules_graph, &vehicles, vehicle, root, unknown, chosen).map_err(shacl)
}

/// The triples the SHACL-AF rules of `shapes` (read from graph `name`) infer from `data`.
fn infer(
    shapes: &Shapes,
    name: &NamedNode,
    shapes_graph: &StoreGraph,
    data: &StoreGraph,
    evaluator: &Evaluator,
) -> Result<Inferred, PgrError> {
    let ev = Ev::new(evaluator);
    Inference::new(shapes, data)
        .with_evaluator(&ev)
        .with_shapes_graph(name, shapes_graph)
        .run()
        .map_err(shacl)
}

/// Which edges the request's filter rejects, what it reads and, when the request needs to know
/// ([`Request::graded`]), what the rules say of every edge. `rules`: the vehicle's rules as
/// [`filter_key`] compiled them.
pub(crate) fn rejects(
    store: &Dataset,
    union: bool,
    evaluator: &Evaluator,
    network: &Network,
    request: &Request,
    rules: Option<compat::Compiled>,
) -> Result<Filter, PgrError> {
    let mut disabled = match &request.constraint {
        Some(c) => network.constraint_rejects(c)?,
        None => vec![false; network.graph.edges.len()],
    };
    if request.shapes.is_none() && request.vehicle.is_none() {
        return Ok(Filter {
            disabled,
            reads: FilterReads::Rows,
            grades: None,
            rules_checked: 0,
            unused_rules: None,
        });
    }
    let data = data_graph(store, union, request);
    let mut checks = checks(
        store,
        union,
        evaluator,
        request,
        &data,
        rules,
        request.unknown,
    )?;
    let reads = if checks.any {
        FilterReads::Any
    } else {
        FilterReads::Predicates(std::mem::take(&mut checks.reads))
    };
    let (row_focus, foci) = foci(network, request)?;
    let unused_rules = match &checks.compiled {
        Some(c) => unused_rules(request, c, &data, &checks.inferred, &foci)?,
        None => None,
    };
    let rules = checks.compiled.take().filter(|_| request.graded());
    if rules.is_some() {
        // Each rule by itself, below.
        checks.checks.retain(|c| !c.rules);
    }
    if !checks.checks.is_empty() {
        let ok = validate(&checks.checks, &data, &checks.inferred, evaluator, &foci)?;
        for (r, focus) in network.graph.rows.iter().zip(&row_focus) {
            // A row without a focus node has nothing to check.
            if focus.is_some_and(|f| !ok[f as usize]) {
                disabled[r.id as usize] = true;
            }
        }
    }
    let Some(compiled) = rules else {
        return Ok(Filter {
            disabled,
            reads,
            grades: None,
            rules_checked: 0,
            unused_rules,
        });
    };
    let single = SingleRules {
        store,
        evaluator,
        network,
        request,
        data: &data,
        inferred: &checks.inferred,
        row_focus: &row_focus,
        foci: &foci,
    };
    let (results, rules_checked) = single.results(&compiled, &reads)?;
    let edges = network.graph.edges.len();
    let mut worst = vec![RuleResult::Pass; edges];
    let mut penalties = request.has_penalties().then(|| vec![0.0; edges]);
    for ((rule, _), results) in compiled.rules.iter().zip(&results) {
        let chosen = request.chosen.iter().flatten().find(|c| c.rule == *rule);
        let (fail, unknown) = chosen.map_or((None, None), |c| (c.fail, c.unknown));
        // What each result costs; `None`: the edge is left out.
        let unknown = unknown.or(match request.unknown {
            Unknown::Pass => Some(0.0),
            Unknown::Fail => fail,
        });
        for edge in 0..edges {
            let result = results.of(edge);
            let penalty = match result {
                RuleResult::Pass => continue,
                RuleResult::Unknown => unknown,
                RuleResult::Fail => fail,
            };
            worst[edge] = worst[edge].max(result);
            match (penalty, &mut penalties) {
                (None, _) => disabled[edge] = true,
                (Some(p), Some(sums)) => sums[edge] += p,
                (Some(_), None) => {}
            }
        }
    }
    Ok(Filter {
        disabled,
        reads,
        grades: Some(Grades {
            results: worst,
            penalties,
        }),
        rules_checked,
        unused_rules,
    })
}

/// What to tell the user when no focus node has a value for any of the vehicle's rules: they
/// then let every edge pass that they don't refuse for having none, which is nearly always a
/// forgotten `tt:focus` (#2029). Stops at the first node that has one.
fn unused_rules(
    request: &Request,
    compiled: &compat::Compiled,
    data: &StoreGraph,
    inferred: &Inferred,
    foci: &[&Term],
) -> Result<Option<String>, PgrError> {
    if foci.is_empty() || compiled.edge_paths.is_empty() {
        return Ok(None);
    }
    for batch in foci.chunks(BATCH) {
        let found = data.read(|g| {
            let g = Union(vec![g, inferred]);
            Ok::<_, PgrError>(batch.iter().any(|f| compiled.has_edge_value(&g, f)))
        })?;
        if found {
            return Ok(None);
        }
    }
    /// The paths named; a profile may have dozens.
    const NAMED: usize = 5;
    let paths = &compiled.edge_paths;
    let mut named: Vec<String> = paths.iter().take(NAMED).map(|p| p.to_sparql()).collect();
    if paths.len() > NAMED {
        named.push(format!("{} more", paths.len() - NAMED));
    }
    let rules = request.rules.as_ref().map_or("", NamedNode::as_str);
    let (focus, what) = match &request.focus {
        Some(c) => (
            format!("?{c} (tt:focus)"),
            "Check that this column is the node that has them.",
        ),
        None => (
            "?id".to_owned(),
            "If they are on another node, such as the track of a section, project it as a ?c_ \
             column of the edges and name that with tt:focus.",
        ),
    };
    Ok(Some(format!(
        "The compatibility rules of <{rules}> compared nothing: no edge has a value for any of \
         them. Looked for {} of {focus}. {what}",
        named.join(", ")
    )))
}

/// Tells the query's user `text`, when there is one and somebody asks.
pub(crate) fn tell(text: Option<&str>) {
    if let (Some(text), Some(notes)) = (text, tripletrail_geo::mixed_crs_notes()) {
        notes.note_unused_rules(text);
    }
}

/// The evaluation of a vehicle's rules one by one (decision record 0021): what each says of
/// every edge is kept with the network, so that another choice of the rules, or other penalties,
/// validates nothing again.
struct SingleRules<'a> {
    store: &'a Dataset,
    evaluator: &'a Evaluator,
    network: &'a Network,
    request: &'a Request,
    data: &'a StoreGraph,
    inferred: &'a Inferred,
    row_focus: &'a [Option<u32>],
    foci: &'a [&'a Term],
}

impl SingleRules<'_> {
    /// The results of each of [`compat::Compiled::rules`], in order, and how many of the rules
    /// were checked now.
    fn results(
        &self,
        compiled: &compat::Compiled,
        reads: &FilterReads,
    ) -> Result<(Vec<Arc<RuleResults>>, usize), PgrError> {
        let request = self.request;
        // As in `filter_key`: a vehicle is its values, unless shapes may infer others.
        let name = |n: &Option<NamedNode>| n.as_ref().map(|n| n.as_str().to_owned());
        let shapes = request
            .shapes
            .as_ref()
            .map(|g| (g, &request.shape_nodes, &request.vehicle, &request.given));
        let of_all = format!(
            "{:?}\u{0}{:?}\u{0}{:?}\u{0}{shapes:?}",
            name(&request.rules),
            name(&request.data_graph),
            request.focus,
        );
        let keys: Vec<String> = compiled
            .rules
            .iter()
            .map(|(rule, values)| {
                let values = &compiled.vehicle_values[values.clone()];
                format!("{of_all}\u{0}{rule}\u{0}{values:?}")
            })
            .collect();
        let mut kept: Vec<_> = keys.iter().map(|k| self.network.rule(k)).collect();
        let missing: Vec<Term> = compiled
            .rules
            .iter()
            .zip(&kept)
            .filter(|(_, kept)| kept.is_none())
            .map(|((rule, _), _)| rule.clone())
            .collect();
        if !missing.is_empty() {
            let mut found = self.evaluate(&missing)?.into_iter();
            for (key, kept) in keys.into_iter().zip(&mut kept) {
                if kept.is_none()
                    && let Some(results) = found.next()
                {
                    self.network
                        .keep_rule(key, reads.clone(), Arc::clone(&results));
                    *kept = Some(results);
                }
            }
        }
        Ok((kept.into_iter().flatten().collect(), missing.len()))
    }

    /// What each of `rules` says of every edge. All are checked together first, with what is
    /// unknown failing: only the focus nodes that do not pass need the rules one by one.
    fn evaluate(&self, rules: &[Term]) -> Result<Vec<Arc<RuleResults>>, PgrError> {
        let all = self.check(rules, Unknown::Fail)?.0;
        let ok = self.validate(all, self.foci)?;
        let left: Vec<u32> = (0..ok.len() as u32).filter(|&f| !ok[f as usize]).collect();
        let nodes: Vec<&Term> = left.iter().map(|&f| self.foci[f as usize]).collect();
        let mut of_focus = vec![RuleResult::Pass; self.foci.len()];
        let mut out = Vec::with_capacity(rules.len());
        for rule in rules {
            let mut results = RuleResults::new(self.network.graph.edges.len());
            if !nodes.is_empty() {
                let rule = std::slice::from_ref(rule);
                let (lenient, open) = self.check(rule, Unknown::Pass)?;
                let passes = self.validate(lenient, &nodes)?;
                let strict = match open {
                    true => {
                        let strict = self.check(rule, Unknown::Fail)?.0;
                        Some(self.validate(strict, &nodes)?)
                    }
                    false => None,
                };
                for (i, &f) in left.iter().enumerate() {
                    of_focus[f as usize] = if !passes[i] {
                        RuleResult::Fail
                    } else if strict.as_ref().is_some_and(|s| !s[i]) {
                        RuleResult::Unknown
                    } else {
                        RuleResult::Pass
                    };
                }
                for (r, focus) in self.network.graph.rows.iter().zip(self.row_focus) {
                    if let Some(f) = focus {
                        results.add(r.id, of_focus[*f as usize]);
                    }
                }
            }
            out.push(Arc::new(results));
        }
        Ok(out)
    }

    /// The check of `rules` alone, and whether they can leave something unknown.
    fn check(&self, rules: &[Term], unknown: Unknown) -> Result<(Check, bool), PgrError> {
        let Some(graph) = &self.request.rules else {
            unreachable!("checked by Request::parse")
        };
        let compiled = compile_rules(
            self.store,
            self.request,
            graph,
            self.data,
            self.inferred,
            unknown,
            Some(rules),
        )?;
        Ok((Check::of_rules(&compiled)?, compiled.open))
    }

    fn validate(&self, check: Check, foci: &[&Term]) -> Result<Vec<bool>, PgrError> {
        validate(&[check], self.data, self.inferred, self.evaluator, foci)
    }
}

/// The graph the shapes validate and read vehicles in: `tt:data_graph`, else the default
/// graph, which is every graph read as one when the store's default graph is their union
/// (#949).
fn data_graph(store: &Dataset, union: bool, request: &Request) -> StoreGraph {
    match &request.data_graph {
        Some(g) => StoreGraph::new(store, g.as_ref().into()),
        None if union => StoreGraph::all(store),
        None => StoreGraph::new(store, GraphNameRef::DefaultGraph),
    }
}

/// The checks a request asks for (`tt:shapes`, `tt:vehicle`), with what they read.
struct Checks {
    checks: Vec<Check>,
    /// What the shapes graph's rules infer, kept in memory.
    inferred: Inferred,
    reads: BTreeSet<String>,
    /// Whether the shapes may read any predicate.
    any: bool,
    /// The vehicle's compiled rules, for the report to name them.
    compiled: Option<compat::Compiled>,
}

fn checks(
    store: &Dataset,
    union: bool,
    evaluator: &Evaluator,
    request: &Request,
    data: &StoreGraph,
    compiled: Option<compat::Compiled>,
    unknown: Unknown,
) -> Result<Checks, PgrError> {
    let mut checks = Vec::new();
    let mut compiled_rules = None;
    let mut reads = BTreeSet::new();
    let mut any = false;
    let mut add_reads = |shapes: &Shapes, reads: &mut BTreeSet<String>| match shapes.reads() {
        Some(r) => reads.extend(r),
        None => any = true,
    };
    // What the shapes graph's rules infer, kept in memory.
    let mut inferred = Inferred::new();
    if let Some(g) = &request.shapes {
        let graph = StoreGraph::new(store, g.as_ref().into());
        let roots: Vec<Term> = request
            .shape_nodes
            .iter()
            .map(|n| n.clone().into())
            .collect();
        let shapes = Shapes::compile_with(&graph, &roots).map_err(shacl)?;
        if shapes.is_empty() {
            return Err(PgrError::Request(format!("no SHACL shapes in graph {g}")));
        }
        if shapes.has_rules() {
            inferred = infer(&shapes, g, &graph, data, evaluator)?;
        }
        add_reads(&shapes, &mut reads);
        let mut predicates = Vec::new();
        graph.predicates(&mut predicates);
        reads.extend(predicates.iter().map(|p| p.as_str().to_owned()));
        let named = roots.iter().filter_map(|r| shapes.shape(r)).collect();
        checks.push(Check {
            shapes,
            named,
            rules: false,
            graph: Some((g.clone(), graph)),
        });
    }
    if let (Some(vehicle), Some(rules)) = (&request.vehicle, &request.rules) {
        let c = match compiled {
            Some(c) => c,
            None => {
                let chosen = request.chosen_rules();
                compile_rules(
                    store,
                    request,
                    rules,
                    data,
                    &inferred,
                    unknown,
                    chosen.as_deref(),
                )?
            }
        };
        let compiled = compiled_rules.insert(c);
        if compiled.checked + compiled.skipped == 0 {
            return Err(PgrError::Request(format!(
                "no compatibility rules in graph {rules}"
            )));
        }
        if compiled.checked == 0 {
            // Every rule skipped: routing would go unfiltered without a word (#949).
            let read = match &request.data_graph {
                Some(g) => format!("graph {g}"),
                None if union => "every graph".to_owned(),
                None => "the default graph".to_owned(),
            };
            if matches!(vehicle, Term::BlankNode(_)) {
                return Err(PgrError::Request(format!(
                    "the vehicle given in the query has none of the values the rules of graph \
                     {rules} compare, so nothing would be checked; give them as rows of \
                     ?v_property and ?v_value"
                )));
            }
            return Err(PgrError::Request(format!(
                "tt:vehicle {vehicle} has none of the values the rules of graph {rules} compare \
                 (read in {read} and in the rules graph), so nothing would be checked; give \
                 the vehicle's graph as tt:data_graph, or load it into the default graph"
            )));
        }
        let check = Check::of_rules(compiled)?;
        add_reads(&check.shapes, &mut reads);
        reads.extend(std::mem::take(&mut compiled.reads));
        if request.shapes.is_some() {
            // The key has the values as stored, not as the shapes' rules infer them.
            reads.extend(std::mem::take(&mut compiled.vehicle_reads));
        }
        checks.push(check);
    }

    Ok(Checks {
        checks,
        inferred,
        reads,
        any,
        compiled: compiled_rules,
    })
}

/// The focus node of every row of the network (`?id`, or the `tt:focus` column), as an
/// index into the distinct focus nodes, in the order they first come.
fn foci<'n>(
    network: &'n Network,
    request: &Request,
) -> Result<(Vec<Option<u32>>, Vec<&'n Term>), PgrError> {
    let column = match &request.focus {
        Some(name) => Some(
            network
                .extras
                .as_ref()
                .and_then(|x| x.names.iter().position(|n| n == name))
                .ok_or_else(|| {
                    PgrError::Request(format!("tt:focus: the edge set does not project ?{name}"))
                })?,
        ),
        None => None,
    };
    let mut index: HashMap<&Term, u32> = HashMap::new();
    let mut foci: Vec<&Term> = Vec::new();
    let mut row_focus = Vec::with_capacity(network.graph.rows.len());
    for (i, r) in network.graph.rows.iter().enumerate() {
        let focus = match column {
            Some(c) => network.extras.as_ref().and_then(|x| x.row(i)[c].as_ref()),
            None => Some(&network.graph.edges[r.id as usize]),
        };
        row_focus.push(focus.map(|f| {
            *index.entry(f).or_insert_with(|| {
                foci.push(f);
                (foci.len() - 1) as u32
            })
        }));
    }
    Ok((row_focus, foci))
}

/// Whether each focus node passes every check, on several threads for many nodes. The data
/// is the store's graph plus `inferred`.
fn validate(
    checks: &[Check],
    data: &StoreGraph,
    inferred: &Inferred,
    evaluator: &Evaluator,
    foci: &[&Term],
) -> Result<Vec<bool>, PgrError> {
    let ev = Ev::new(evaluator);
    let with_inferred = Union(vec![data, inferred]);
    let g: &dyn DataGraph = if inferred.is_empty() {
        data
    } else {
        &with_inferred
    };
    let run = |part: &[&Term]| -> Result<Vec<bool>, PgrError> {
        let mut out = Vec::with_capacity(part.len());
        for batch in part.chunks(BATCH) {
            let validators: Vec<Validator<'_>> =
                checks.iter().map(|c| c.validator(g, &ev)).collect();
            for (c, v) in checks.iter().zip(&validators) {
                c.prefetch(v, batch);
            }
            out.extend(batch.iter().map(|f| {
                checks
                    .iter()
                    .zip(&validators)
                    .all(|(c, v)| c.conforms(v, f))
            }));
            validators
                .iter()
                .find_map(Validator::take_error)
                .map_or(Ok(()), |e| Err(shacl(e)))?;
        }
        Ok(out)
    };
    // On the query pool (#728), in parts of at least 1024 foci.
    let mut out = Vec::with_capacity(foci.len());
    for part in tripletrail_store::par::chunks_sized(foci.len(), PARALLEL_FROM, 1024, |range| {
        run(&foci[range])
    }) {
        out.extend(part?);
    }
    Ok(out)
}

/// `tt:compatibilityShapes`: the shapes a vehicle's rules compile to, one row per triple
/// (`tt:subject`, `tt:predicate`, `tt:object`).
pub(crate) fn compatibility_table(
    store: &Dataset,
    union: bool,
    request: &Request,
) -> Result<Vec<Row>, PgrError> {
    let Some(rules) = &request.rules else {
        unreachable!("checked by Request::parse")
    };
    let data = data_graph(store, union, request);
    let compiled = compile_rules(
        store,
        request,
        rules,
        &data,
        &Inferred::new(),
        request.unknown,
        request.chosen_rules().as_deref(),
    )?;
    Ok(triple_rows(compiled.graph.iter()))
}

/// `tt:shaclRules`: the triples the SHACL-AF rules of the `tt:shapes` graph infer from the
/// default graph (or `tt:data_graph`), one row per triple (`tt:subject`, `tt:predicate`,
/// `tt:object`). Nothing is written: `INSERT ... WHERE { SERVICE ... }` stores them.
pub(crate) fn rules_table(
    store: &Dataset,
    union: bool,
    evaluator: &Evaluator,
    request: &Request,
) -> Result<Vec<Row>, PgrError> {
    let Some(g) = &request.shapes else {
        unreachable!("checked by Request::parse")
    };
    let data = data_graph(store, union, request);
    let graph = StoreGraph::new(store, g.as_ref().into());
    let shapes = Shapes::compile(&graph).map_err(shacl)?;
    if !shapes.has_rules() {
        return Err(PgrError::Request(format!("no SHACL rules in graph {g}")));
    }
    Ok(triple_rows(
        infer(&shapes, g, &graph, &data, evaluator)?
            .iter()
            .map(Into::into),
    ))
}

fn triple_rows<'a>(triples: impl Iterator<Item = oxigraph::model::TripleRef<'a>>) -> Vec<Row> {
    triples
        .map(|t| {
            vec![
                Some(t.subject.into_owned().into()),
                Some(t.predicate.into_owned().into()),
                Some(t.object.into_owned()),
            ]
        })
        .collect()
}

/// The columns of `tt:compatibilityReport`. `seq` and `agg_cost` are those of route mode's
/// steps (#953), unbound in edge mode; `conforms` is whether the filter keeps the row's edge,
/// `result` what the row's rule, or the step, says: `pass`, `unknown` or `fail` (#941).
pub(crate) const REPORT_COLUMNS: &[&str] = &[
    "edge",
    "focus_node",
    "rule",
    "path",
    "value",
    "vehicle_value",
    "message",
    "seq",
    "agg_cost",
    "conforms",
    "result",
];

/// The columns of `tt:routeBlockers`: those of the report, then its own.
pub(crate) const BLOCKER_COLUMNS: &[&str] = &[
    "edge",
    "focus_node",
    "rule",
    "path",
    "value",
    "vehicle_value",
    "message",
    "seq",
    "agg_cost",
    "conforms",
    "result",
    "source",
    "target",
    "start_vid",
    "end_vid",
    "reason",
];

/// Where [`REPORT_COLUMNS`] has `seq`, `agg_cost` and `conforms`.
const RULE: usize = 2;
const SEQ: usize = 7;
const AGG_COST: usize = 8;
const CONFORMS: usize = 9;
const RESULT: usize = 10;

fn result(name: &str) -> Option<Term> {
    Some(Literal::from(name).into())
}

/// What the rows of an edge's failing and unknown rules say of the edge.
fn overall(rows: &[Row]) -> &'static str {
    if rows.is_empty() {
        "pass"
    } else if rows.iter().all(|r| r[RESULT] == result("unknown")) {
        "unknown"
    } else {
        "fail"
    }
}

/// The one focus node of an edge, when it has one, and its failing and unknown rows.
type EdgeRows<'a> = (Option<&'a Term>, Vec<Row>);

/// The rule inputs of a report, ready to check edges with.
struct Reporter<'a> {
    network: &'a Network,
    request: &'a Request,
    evaluator: &'a Evaluator,
    data: StoreGraph,
    /// With what is unknown passing.
    checks: Checks,
    /// The vehicle's rules with what is unknown failing, when some can be: a rule that fails
    /// only here is unknown.
    strict: Option<(Check, compat::Compiled)>,
    /// The edges `tt:constraint` rejects.
    rejected: Option<Vec<bool>>,
    /// The focus node of each row of the network, as an index in `foci`.
    row_focus: Vec<Option<u32>>,
    foci: Vec<&'a Term>,
}

impl<'a> Reporter<'a> {
    fn new(
        store: &Dataset,
        union: bool,
        evaluator: &'a Evaluator,
        network: &'a Network,
        request: &'a Request,
    ) -> Result<Self, PgrError> {
        let data = data_graph(store, union, request);
        let checks = if request.shapes.is_some() || request.vehicle.is_some() {
            checks(store, union, evaluator, request, &data, None, Unknown::Pass)?
        } else {
            Checks {
                checks: Vec::new(),
                inferred: Inferred::new(),
                reads: BTreeSet::new(),
                any: false,
                compiled: None,
            }
        };
        let strict = match (&checks.compiled, &request.rules) {
            (Some(c), Some(rules)) if c.open => {
                let inferred = &checks.inferred;
                let c = compile_rules(
                    store,
                    request,
                    rules,
                    &data,
                    inferred,
                    Unknown::Fail,
                    request.chosen_rules().as_deref(),
                )?;
                Some((Check::of_rules(&c)?, c))
            }
            _ => None,
        };
        let rejected = match &request.constraint {
            Some(c) => Some(network.constraint_rejects(c)?),
            None => None,
        };
        let (row_focus, foci) = foci(network, request)?;
        if let Some(c) = &checks.compiled {
            tell(unused_rules(request, c, &data, &checks.inferred, &foci)?.as_deref());
        }
        Ok(Self {
            network,
            request,
            evaluator,
            data,
            checks,
            strict,
            rejected,
            row_focus,
            foci,
        })
    }

    /// The focus nodes of all rows of each of `edges`, each once, as indices in `foci`.
    fn foci_of(&self, edges: impl Iterator<Item = u32>) -> HashMap<u32, Vec<u32>> {
        let mut foci_of: HashMap<u32, Vec<u32>> = edges.map(|e| (e, Vec::new())).collect();
        for (r, f) in self.network.graph.rows.iter().zip(&self.row_focus) {
            if let (Some(list), Some(f)) = (foci_of.get_mut(&r.id), f)
                && !list.contains(f)
            {
                list.push(*f);
            }
        }
        foci_of
    }

    /// Corrects `rows`, each with its edge, where another focus node of the edge than the
    /// row's own fails: the filter leaves the edge out, whatever is only unknown of this one.
    fn settle(&self, rows: &mut [(u32, Row)]) -> Result<(), PgrError> {
        let kept = self.keeps("pass");
        let foci_of = self.foci_of(
            rows.iter()
                .filter(|(_, row)| row[CONFORMS] == kept)
                .map(|(edge, _)| *edge),
        );
        let several = || foci_of.iter().filter(|(_, foci)| foci.len() > 1);
        let mut nodes: Vec<u32> = several().flat_map(|(_, foci)| foci).copied().collect();
        nodes.sort_unstable();
        nodes.dedup();
        let mut fails: HashSet<u32> = HashSet::new();
        for part in nodes.chunks(BATCH) {
            let batch: Vec<&Term> = part.iter().map(|&f| self.foci[f as usize]).collect();
            for (f, found) in part.iter().zip(self.results(&batch)?) {
                if overall(&found) == "fail" {
                    fails.insert(*f);
                }
            }
        }
        let left_out: HashSet<u32> = several()
            .filter(|(_, foci)| foci.iter().any(|f| fails.contains(f)))
            .map(|(edge, _)| *edge)
            .collect();
        for (edge, row) in rows {
            if left_out.contains(edge) {
                row[CONFORMS] = self.keeps("fail");
            }
        }
        Ok(())
    }

    /// The rows of each of `edges`, as [`Self::edge_rows`] gives them.
    ///
    /// An edge has the focus nodes of all its rows (one per track, say), each once: like the
    /// filter, which leaves an edge out when any of its rows fails (#2022).
    fn rows_of(&self, edges: &[u32]) -> Result<Vec<EdgeRows<'a>>, PgrError> {
        let foci_of = self.foci_of(edges.iter().copied());
        // The focus nodes, each once, checked together.
        let mut index: HashMap<u32, usize> = HashMap::new();
        let mut batch: Vec<&Term> = Vec::new();
        for f in edges.iter().flat_map(|edge| &foci_of[edge]) {
            index.entry(*f).or_insert_with(|| {
                batch.push(self.foci[*f as usize]);
                batch.len() - 1
            });
        }
        let mut found = Vec::new();
        for part in batch.chunks(BATCH) {
            found.extend(self.results(part)?);
        }
        Ok(edges
            .iter()
            .map(|edge| {
                let checked = &foci_of[edge];
                let results: Vec<Row> = checked
                    .iter()
                    .flat_map(|f| found[index[f]].iter().cloned())
                    .collect();
                // The edge is about one node only when one was checked.
                let focus = match checked[..] {
                    [f] => Some(self.foci[f as usize]),
                    _ => None,
                };
                (focus, self.edge_rows(*edge, focus, &results))
            })
            .collect())
    }

    /// Whether a failing or unknown row leaves its edge out: not when its rule only adds a
    /// penalty, or passes what is unknown.
    fn leaves_out(&self, row: &Row) -> bool {
        let mut chosen = self.request.chosen.iter().flatten();
        let chosen = chosen.find(|c| row[RULE].as_ref() == Some(&c.rule));
        if chosen.is_some_and(|c| c.fail.is_some()) {
            return false;
        }
        row[RESULT] != result("unknown")
            || (self.request.unknown == Unknown::Fail && chosen.is_none_or(|c| c.unknown.is_none()))
    }

    /// The row of an edge that `tt:constraint` rejects.
    fn constraint_row(&self, edge: u32, focus: Option<&Term>) -> Row {
        let mut row = vec![None; REPORT_COLUMNS.len()];
        row[0] = Some(self.network.graph.edges[edge as usize].clone());
        row[1] = focus.cloned();
        row[6] = self
            .request
            .constraint
            .as_ref()
            .map(|c| Literal::from(format!("tt:constraint {c} is false")).into());
        row[RESULT] = result("fail");
        row
    }

    /// The rows of an edge whose focus node, or focus nodes, have the results `found`, each with
    /// whether the filter keeps the edge.
    fn edge_rows(&self, edge: u32, focus: Option<&Term>, found: &[Row]) -> Vec<Row> {
        let mut rows = Vec::with_capacity(found.len());
        if self.rejects(edge) {
            rows.push(self.constraint_row(edge, focus));
        }
        rows.extend(found.iter().cloned());
        let conforms = self.keeps(overall(&rows));
        for row in &mut rows {
            row[0] = Some(self.network.graph.edges[edge as usize].clone());
            row[CONFORMS].clone_from(&conforms);
        }
        rows
    }

    /// Whether the filter keeps an edge with this result.
    fn keeps(&self, result: &str) -> Option<Term> {
        let kept = match result {
            "fail" => false,
            "unknown" => self.request.unknown == Unknown::Pass,
            _ => true,
        };
        Some(Literal::from(kept).into())
    }

    fn rejects(&self, edge: u32) -> bool {
        self.rejected.as_ref().is_some_and(|r| r[edge as usize])
    }

    /// The failing and the unknown results of each focus node of `batch`, as rows without the
    /// edge.
    fn results(&self, batch: &[&Term]) -> Result<Vec<Vec<Row>>, PgrError> {
        let mut found: Vec<Vec<Row>> = vec![Vec::new(); batch.len()];
        let Checks {
            checks,
            inferred,
            compiled,
            ..
        } = &self.checks;
        if checks.is_empty() {
            return Ok(found);
        }
        let ev = Ev::new(self.evaluator);
        let with_inferred = Union(vec![&self.data, inferred]);
        let g: &dyn DataGraph = if inferred.is_empty() {
            &self.data
        } else {
            &with_inferred
        };
        let validators: Vec<Validator<'_>> = checks.iter().map(|c| c.validator(g, &ev)).collect();
        for (c, v) in checks.iter().zip(&validators) {
            c.prefetch(v, batch);
            let rules = compiled.as_ref().filter(|_| c.rules);
            for (k, focus) in batch.iter().enumerate() {
                c.report(v, focus, &mut |r| {
                    result_rows(&r, rules, g, "fail", &mut found[k]);
                });
            }
        }
        if let Some((check, compiled)) = &self.strict {
            let v = check.validator(g, &ev);
            check.prefetch(&v, batch);
            for (k, focus) in batch.iter().enumerate() {
                let failed: HashSet<Term> = found[k].iter().filter_map(|r| r[2].clone()).collect();
                check.report(&v, focus, &mut |r| {
                    let rule = compiled.source_of(&r).map(|s| &s.rule);
                    if !rule.is_some_and(|rule| failed.contains(rule)) {
                        result_rows(&r, Some(compiled), g, "unknown", &mut found[k]);
                    }
                });
            }
        }
        validators
            .iter()
            .find_map(Validator::take_error)
            .map_or(Ok(()), |e| Err(shacl(e)))?;
        Ok(found)
    }
}

/// `tt:compatibilityReport`, edge mode (#952): for every edge of the network that the
/// request's filter would leave out, or that a rule cannot tell about, one row per such
/// result ([`REPORT_COLUMNS`]): the edge, its focus node, the rule (the `compat:Rule`, or the
/// shape of `tt:shapes`), the path, the edge's value (one row each; unbound when it has none),
/// the vehicle's value (one row each) and the message. An edge `tt:constraint` rejects has a row with the
/// constraint as message. In the order of the edges, at most `limit` rows: validation stops
/// once that many are found.
pub(crate) fn report_table(
    store: &Dataset,
    union: bool,
    evaluator: &Evaluator,
    network: &Network,
    request: &Request,
    limit: Option<usize>,
) -> Result<Vec<Row>, PgrError> {
    let limit = limit.unwrap_or(usize::MAX);
    let reporter = Reporter::new(store, union, evaluator, network, request)?;
    let (row_focus, foci) = (&reporter.row_focus, &reporter.foci);
    // The edges of each focus node, each once, in the order of the rows.
    let mut edges_of: Vec<Vec<u32>> = vec![Vec::new(); foci.len()];
    let mut unfocused = Vec::new();
    for (r, focus) in network.graph.rows.iter().zip(row_focus) {
        let list = match focus {
            Some(f) => &mut edges_of[*f as usize],
            None => &mut unfocused,
        };
        if !list.contains(&r.id) {
            list.push(r.id);
        }
    }
    let mut out: Vec<(u32, Row)> = Vec::new();
    for (start, batch) in (0..).step_by(BATCH).zip(foci.chunks(BATCH)) {
        if out.len() >= limit {
            break;
        }
        for (k, rows) in reporter.results(batch)?.into_iter().enumerate() {
            for &edge in &edges_of[start + k] {
                let rows = reporter.edge_rows(edge, Some(foci[start + k]), &rows);
                out.extend(rows.into_iter().map(|row| (edge, row)));
            }
            if out.len() >= limit {
                break;
            }
        }
    }
    if out.len() < limit {
        for edge in unfocused.into_iter().filter(|&e| reporter.rejects(e)) {
            let rows = reporter.edge_rows(edge, None, &[]);
            out.extend(rows.into_iter().map(|row| (edge, row)));
        }
    }
    out.truncate(limit);
    reporter.settle(&mut out)?;
    Ok(out.into_iter().map(|(_, row)| row).collect())
}

/// `tt:compatibilityReport`, route mode (#953): for each step of a route found without the
/// rules (`steps`: the edge's id in the network and the cost of the route up to it), one row
/// with `seq`, `edge`, `agg_cost` and `conforms`, then one row per failing result of its
/// edge, as in edge mode, with the same `seq` and `agg_cost`. An edge with several focus nodes
/// has the results of each.
pub(crate) fn report_route_table(
    store: &Dataset,
    union: bool,
    evaluator: &Evaluator,
    network: &Network,
    request: &Request,
    steps: &[(u32, Option<Term>)],
) -> Result<Vec<Row>, PgrError> {
    let reporter = Reporter::new(store, union, evaluator, network, request)?;
    let edges: Vec<u32> = steps.iter().map(|s| s.0).collect();
    let found = reporter.rows_of(&edges)?;
    let mut out = Vec::new();
    for (seq, ((edge, agg_cost), (focus, rows))) in steps.iter().zip(found).enumerate() {
        let seq: Term = Literal::from((seq + 1) as i64).into();
        let mut step = vec![None; REPORT_COLUMNS.len()];
        step[0] = Some(network.graph.edges[*edge as usize].clone());
        step[1] = focus.cloned();
        let all = overall(&rows);
        step[CONFORMS] = reporter.keeps(all);
        step[RESULT] = result(all);
        out.push(step);
        out.extend(rows);
        for row in out.iter_mut().rev().take_while(|r| r[SEQ].is_none()) {
            row[SEQ] = Some(seq.clone());
            row[AGG_COST] = agg_cost.clone();
        }
    }
    out.truncate(request.limit.unwrap_or(usize::MAX));
    Ok(out)
}

/// Why there is no route from one vertex to another, for `tt:routeBlockers` (#945).
pub(crate) enum Blocked<'a> {
    /// `tt:reason` of a pair that no left-out edge explains.
    Reason(&'static str),
    /// The left-out edges to allow, with the vertices of the graph they were found in.
    Edges(Vec<Crossed>, &'a [Term]),
}

impl Blocked<'_> {
    /// About the bytes it takes, with the two terms it is kept with.
    pub(crate) fn bytes(&self) -> usize {
        let crossed = match self {
            Self::Edges(crossed, _) => size_of_val(crossed.as_slice()),
            Self::Reason(_) => 0,
        };
        size_of::<(&Term, &Term, Self)>() + crossed
    }
}

/// `tt:routeBlockers`: for each start and end without a route, one row per result that leaves
/// out an edge of the route that crosses the fewest left-out edges, or one row with the reason.
pub(crate) fn blockers_table(
    store: &Dataset,
    union: bool,
    evaluator: &Evaluator,
    network: &Network,
    request: &Request,
    pairs: &[(&Term, &Term, Blocked<'_>)],
) -> Result<Vec<Row>, PgrError> {
    let mut edges: Vec<u32> = pairs
        .iter()
        .flat_map(|(_, _, blocked)| match blocked {
            Blocked::Edges(crossed, _) => crossed.as_slice(),
            Blocked::Reason(_) => &[],
        })
        .map(|c| c.edge)
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let mut why: HashMap<u32, Vec<Row>> = HashMap::new();
    if !edges.is_empty() {
        let reporter = Reporter::new(store, union, evaluator, network, request)?;
        for (edge, (focus, mut rows)) in edges.iter().zip(reporter.rows_of(&edges)?) {
            rows.retain(|row| reporter.leaves_out(row));
            if rows.is_empty() {
                // Written since the filter was made: the edge itself is still the answer.
                let mut row = vec![None; REPORT_COLUMNS.len()];
                row[0] = Some(network.graph.edges[*edge as usize].clone());
                row[1] = focus.cloned();
                row[RESULT] = result("fail");
                rows.push(row);
            }
            for row in &mut rows {
                row[CONFORMS] = Some(Literal::from(false).into());
            }
            why.insert(*edge, rows);
        }
    }
    let mut out = Rows::default();
    for (start, end, blocked) in pairs {
        go_on()?;
        let own = |source: Option<Term>, target: Option<Term>, reason: &str| {
            [
                source,
                target,
                Some((*start).clone()),
                Some((*end).clone()),
                result(reason),
            ]
        };
        match blocked {
            Blocked::Reason(reason) => {
                let mut row = vec![None; REPORT_COLUMNS.len()];
                row.extend(own(None, None, reason));
                out.push(row);
            }
            Blocked::Edges(crossed, vertices) => {
                for c in crossed {
                    let vertex = |v: u32| Some(vertices[v as usize].clone());
                    for row in &why[&c.edge] {
                        let mut row = row.clone();
                        row[SEQ] = Some(Literal::from(i64::from(c.seq)).into());
                        row[AGG_COST] = Some(Literal::from(c.agg_cost).into());
                        row.extend(own(vertex(c.from), vertex(c.to), "blocked"));
                        out.push(row);
                    }
                }
            }
        }
    }
    Ok(out.into_vec())
}

/// The rows of one failing or unknown result (without the edge): one per value of the edge and of the
/// vehicle. The path and value are the result's, or else those of its first detail with a
/// path (a compiled rule whose missing value passes is an `sh:or` of the node shape); a
/// result without a value (`sh:hasValue`, `sh:minCount`) shows the edge's values.
fn result_rows(
    r: &ValidationResult<'_>,
    rules: Option<&compat::Compiled>,
    g: &dyn DataGraph,
    says: &str,
    out: &mut Vec<Row>,
) {
    fn with_path<'r, 'a>(r: &'r ValidationResult<'a>) -> Option<&'r ValidationResult<'a>> {
        if r.result_path.is_some() {
            return Some(r);
        }
        r.details.iter().find_map(with_path)
    }
    let source = rules.and_then(|c| c.source_of(r));
    let rule = source.map_or_else(|| r.source_shape.clone(), |s| s.rule.clone());
    let at = with_path(r).unwrap_or(r);
    let path = at.result_path.as_deref();
    let values: Vec<Option<Term>> = match (&at.value, path) {
        (Some(v), _) if !(at.result_path.is_none() && *v == r.focus_node) => {
            // A compiled rule on a `compat:fallbackPath` has a detail for each value.
            let mut values = vec![Some(v.clone())];
            let same = |d: &&ValidationResult<'_>| d.source_shape == at.source_shape;
            for d in r.details.iter().filter(same) {
                if d.value.is_some() && !values.contains(&d.value) {
                    values.push(d.value.clone());
                }
            }
            values
        }
        (_, Some(p)) => {
            let v: Vec<Option<Term>> = p.values(g, &r.focus_node).into_iter().map(Some).collect();
            if v.is_empty() { vec![None] } else { v }
        }
        _ => vec![None],
    };
    let vehicle: Vec<Option<Term>> = match source {
        Some(s) if !s.vehicle_values.is_empty() => {
            s.vehicle_values.iter().cloned().map(Some).collect()
        }
        _ => vec![None],
    };
    let path = path.map(path_term);
    for value in &values {
        let message = match rules {
            Some(c) => c.message(r, value.as_ref()),
            None => compat::Compiled::message_of(r),
        }
        .map(|m| Term::from(Literal::from(m)));
        for v in &vehicle {
            out.push(vec![
                None,
                Some(r.focus_node.clone()),
                Some(rule.clone()),
                path.clone(),
                value.clone(),
                v.clone(),
                message.clone(),
                None,
                None,
                None, // Of the edge: see `Reporter::edge_rows`.
                result(says),
            ]);
        }
    }
}

/// A path as a report shows it: a predicate as its IRI, any other path in SPARQL syntax.
fn path_term(p: &Path) -> Term {
    match p.as_predicate() {
        Some(n) => n.clone().into(),
        None => Literal::from(p.to_sparql()).into(),
    }
}
