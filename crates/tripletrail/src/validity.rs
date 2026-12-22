//! Where an entity's validity lives (#302): `tts:validity` in a dataset's shapes, read into
//! [`Declaration`]s, and the property functions `tt:validity`, `tt:validAt` and
//! `tt:validDuring` that read it.
//!
//! A node shape declares the validity of its classes' instances (`sh:targetClass`, or the
//! shape itself when it is a class) with `tts:validity`, whose value is
//!
//! - a predicate, or a node with `sh:path`: the path to the entity's temporal entity (an
//!   OWL-Time instant or interval, a DCAT period, a schema.org event: whatever `tt:hasPeriod`
//!   reads), or to a temporal value (a date, a date-time, a `tt:period`);
//! - a node with `tts:start` and/or `tts:end`: the paths to the first and last day or instant
//!   of validity, a missing side or value leaving that side open.
//!
//! Without `tts:validity`, the map's `tts:time` marks on the shape's property shapes
//! (`tts:Time-Start`, `tts:Time-End`, `tts:Time-Instant`, #37) declare it the same way.
//!
//! An entity of no declared class is valid in the period of each `time:hasTime` of it (as
//! `tt:hasPeriod` reads it), from its `dcat:startDate` or `schema:startDate` to its
//! `dcat:endDate` or `schema:endDate`, and from its `schema:validFrom` to its
//! `schema:validThrough`.
//!
//! The rewrite reads the declarations of the engine that parses the query
//! ([`crate::Engine::set_validity`]), passed in with [`scoped`].

use oxigraph::model::vocab::{rdf, rdfs};
use oxigraph::model::{Graph, NamedNode, NamedOrBlankNodeRef, TermRef};
use spargebra::algebra::{Expression, Function, GraphPattern, PropertyPathExpression};
use spargebra::term::{GroundTerm, NamedNodePattern, TermPattern, TriplePattern, Variable};
use std::cell::RefCell;
use std::sync::Arc;

const TTS: &str = "http://w3id.org/tripletrail/shapes#";
const SH: &str = "http://www.w3.org/ns/shacl#";
const SCHEMA: &str = "schema.org/";
const TT: &str = crate::ttfn::MG;
const OWL_CLASS: &str = "http://www.w3.org/2002/07/owl#Class";

/// Where the validity of the instances of a class is.
#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    pub class: NamedNode,
    pub how: How,
}

/// The paths to an entity's validity.
#[derive(Clone, Debug, PartialEq)]
pub enum How {
    /// To its temporal entity, or a temporal value.
    Entity(PropertyPathExpression),
    /// To the start and the end of validity (at least one).
    Sides {
        start: Option<PropertyPathExpression>,
        end: Option<PropertyPathExpression>,
    },
}

/// The declarations of a shapes graph, in the order of their classes.
pub fn declarations(shapes: &Graph) -> Vec<Declaration> {
    match with_generated(shapes) {
        Some(completed) => declarations_of(&completed),
        None => declarations_of(shapes),
    }
}

/// `shapes` with what the generated shapes say of the property shapes it marks with
/// `tts:time` by their generated IRI (`urn:tripletrail:shape:{class}:{property}`, as the
/// shapes documentation shows) but does not hold itself: the node shape that owns one, its
/// target class and its path. A set the server adds to the generated shapes marks them that
/// way, and reads the rest from shapes made from the data. `None` when nothing is missing.
fn with_generated(shapes: &Graph) -> Option<Graph> {
    let sh = |n: &str| NamedNode::new_unchecked(format!("{SH}{n}"));
    let (property, path, target) = (sh("property"), sh("path"), sh("targetClass"));
    let time = NamedNode::new_unchecked(format!("{TTS}time"));
    let mut added = Vec::new();
    for t in shapes.triples_for_predicate(&time) {
        let NamedOrBlankNodeRef::NamedNode(ps) = t.subject else {
            continue;
        };
        let Some((node, class, prop)) = generated_parts(ps.as_str()) else {
            continue;
        };
        let ps = ps.into_owned();
        let owned = shapes
            .subjects_for_predicate_object(&property, &ps)
            .next()
            .is_some();
        if !owned {
            added.push(oxigraph::model::Triple::new(
                node.clone(),
                property.clone(),
                ps.clone(),
            ));
            if shapes
                .object_for_subject_predicate(&node, &target)
                .is_none()
            {
                added.push(oxigraph::model::Triple::new(
                    node.clone(),
                    target.clone(),
                    class,
                ));
            }
        }
        if shapes.object_for_subject_predicate(&ps, &path).is_none() {
            added.push(oxigraph::model::Triple::new(ps, path.clone(), prop));
        }
    }
    if added.is_empty() {
        return None;
    }
    let mut out = shapes.clone();
    for t in &added {
        out.insert(t);
    }
    Some(out)
}

/// The node shape, class and property a generated property shape's IRI names.
fn generated_parts(iri: &str) -> Option<(NamedNode, NamedNode, NamedNode)> {
    let rest = iri.strip_prefix("urn:tripletrail:shape:")?;
    let (class, prop) = rest.split_once(':')?;
    let node = NamedNode::new(format!("urn:tripletrail:shape:{class}")).ok()?;
    Some((
        node,
        NamedNode::new(percent_decode(class)?).ok()?,
        NamedNode::new(percent_decode(prop)?).ok()?,
    ))
}

/// Undoes the generated shapes' percent-encoding.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn declarations_of(shapes: &Graph) -> Vec<Declaration> {
    let tts = |n: &str| NamedNode::new_unchecked(format!("{TTS}{n}"));
    let sh = |n: &str| NamedNode::new_unchecked(format!("{SH}{n}"));
    let validity = tts("validity");
    let mut out: Vec<Declaration> = Vec::new();
    let mut shapes_of: Vec<NamedOrBlankNodeRef<'_>> = shapes
        .triples_for_predicate(&validity)
        .map(|t| t.subject)
        .collect();
    // Shapes that mark a time for the map (#37), when they have no tts:validity.
    let time = tts("time");
    let property = sh("property");
    for t in shapes.triples_for_predicate(&time) {
        for owner in shapes.subjects_for_predicate_object(&property, t.subject) {
            shapes_of.push(owner);
        }
    }
    shapes_of.sort_by_key(|s| s.to_string());
    shapes_of.dedup();
    for shape in shapes_of {
        let how = match shapes.object_for_subject_predicate(shape, &validity) {
            Some(v) => declared(shapes, v),
            None => marked(shapes, shape),
        };
        let Some(how) = how else { continue };
        for class in classes(shapes, shape) {
            let d = Declaration {
                class,
                how: how.clone(),
            };
            if !out.contains(&d) {
                out.push(d);
            }
        }
    }
    out.sort_by(|a, b| a.class.as_str().cmp(b.class.as_str()));
    out
}

/// The classes a node shape targets: `sh:targetClass`, and itself when it is a class.
fn classes(shapes: &Graph, shape: NamedOrBlankNodeRef<'_>) -> Vec<NamedNode> {
    let target = NamedNode::new_unchecked(format!("{SH}targetClass"));
    let mut out: Vec<NamedNode> = shapes
        .objects_for_subject_predicate(shape, &target)
        .filter_map(|o| match o {
            TermRef::NamedNode(n) => Some(n.into_owned()),
            _ => None,
        })
        .collect();
    if let NamedOrBlankNodeRef::NamedNode(n) = shape {
        let is_class = shapes
            .objects_for_subject_predicate(shape, rdf::TYPE)
            .any(|t| match t {
                TermRef::NamedNode(t) => {
                    t == rdfs::CLASS
                        || t.as_str() == OWL_CLASS
                        || t.as_str() == format!("{SH}ShapeClass")
                }
                _ => false,
            });
        if is_class {
            out.push(n.into_owned());
        }
    }
    out
}

/// The value of `tts:validity`.
fn declared(shapes: &Graph, v: TermRef<'_>) -> Option<How> {
    let node = match v {
        TermRef::NamedNode(n) => NamedOrBlankNodeRef::NamedNode(n),
        TermRef::BlankNode(b) => NamedOrBlankNodeRef::BlankNode(b),
        _ => return None,
    };
    let at = |name: &str, ns: &str| {
        shapes
            .object_for_subject_predicate(node, &NamedNode::new_unchecked(format!("{ns}{name}")))
            .and_then(|p| path(shapes, p, 0))
    };
    if let Some(p) = at("path", SH) {
        return Some(How::Entity(p));
    }
    let (start, end) = (at("start", TTS), at("end", TTS));
    if start.is_some() || end.is_some() {
        return Some(How::Sides { start, end });
    }
    // A predicate on its own.
    match v {
        TermRef::NamedNode(n) => Some(How::Entity(PropertyPathExpression::NamedNode(
            n.into_owned(),
        ))),
        _ => None,
    }
}

/// The `tts:time` marks of a shape's property shapes, as a validity.
fn marked(shapes: &Graph, shape: NamedOrBlankNodeRef<'_>) -> Option<How> {
    let sh = |n: &str| NamedNode::new_unchecked(format!("{SH}{n}"));
    let time = NamedNode::new_unchecked(format!("{TTS}time"));
    let (mut start, mut end, mut instant) = (None, None, None);
    for p in shapes.objects_for_subject_predicate(shape, &sh("property")) {
        let p = match p {
            TermRef::NamedNode(n) => NamedOrBlankNodeRef::NamedNode(n),
            TermRef::BlankNode(b) => NamedOrBlankNodeRef::BlankNode(b),
            _ => continue,
        };
        let Some(TermRef::NamedNode(role)) = shapes.object_for_subject_predicate(p, &time) else {
            continue;
        };
        let Some(path) = shapes
            .object_for_subject_predicate(p, &sh("path"))
            .and_then(|t| path(shapes, t, 0))
        else {
            continue;
        };
        let slot = match role.as_str().strip_prefix(TTS) {
            Some("Time-Start") => &mut start,
            Some("Time-End") => &mut end,
            Some("Time-Instant") => &mut instant,
            _ => continue,
        };
        slot.get_or_insert(path);
    }
    if start.is_some() || end.is_some() {
        Some(How::Sides { start, end })
    } else {
        instant.map(How::Entity)
    }
}

/// A SHACL property path as a SPARQL one.
fn path(shapes: &Graph, p: TermRef<'_>, depth: usize) -> Option<PropertyPathExpression> {
    use PropertyPathExpression as P;
    if depth > 32 {
        return None;
    }
    let node = match p {
        TermRef::NamedNode(n) => return Some(P::NamedNode(n.into_owned())),
        TermRef::BlankNode(b) => NamedOrBlankNodeRef::BlankNode(b),
        _ => return None,
    };
    let sh = |n: &str| NamedNode::new_unchecked(format!("{SH}{n}"));
    let one = |name: &str| {
        shapes
            .object_for_subject_predicate(node, &sh(name))
            .and_then(|q| path(shapes, q, depth + 1))
    };
    if let Some(q) = one("inversePath") {
        return Some(P::Reverse(Box::new(q)));
    }
    if let Some(q) = one("zeroOrMorePath") {
        return Some(P::ZeroOrMore(Box::new(q)));
    }
    if let Some(q) = one("oneOrMorePath") {
        return Some(P::OneOrMore(Box::new(q)));
    }
    if let Some(q) = one("zeroOrOnePath") {
        return Some(P::ZeroOrOne(Box::new(q)));
    }
    let members = |head: TermRef<'_>| -> Option<Vec<PropertyPathExpression>> {
        let mut out = Vec::new();
        let mut cell = head;
        while cell != TermRef::from(rdf::NIL) {
            let c = match cell {
                TermRef::BlankNode(b) => NamedOrBlankNodeRef::BlankNode(b),
                TermRef::NamedNode(n) => NamedOrBlankNodeRef::NamedNode(n),
                _ => return None,
            };
            out.push(path(
                shapes,
                shapes.object_for_subject_predicate(c, rdf::FIRST)?,
                depth + 1,
            )?);
            cell = shapes.object_for_subject_predicate(c, rdf::REST)?;
            if out.len() > 64 {
                return None;
            }
        }
        Some(out)
    };
    let fold = |items: Vec<P>, f: fn(Box<P>, Box<P>) -> P| {
        items.into_iter().reduce(|a, b| f(Box::new(a), Box::new(b)))
    };
    if let Some(list) = shapes.object_for_subject_predicate(node, &sh("alternativePath")) {
        return fold(members(list)?, P::Alternative);
    }
    // A list is a sequence.
    if shapes
        .object_for_subject_predicate(node, rdf::FIRST)
        .is_some()
    {
        return fold(members(p)?, P::Sequence);
    }
    None
}

/// Gives the declarations to parse a query with (see [`crate::Engine::set_validity_source`]).
/// It is given the engine that parses, so it can read the data (#1482).
pub type Source = Arc<dyn Fn(&crate::Engine) -> Arc<Vec<Declaration>> + Send + Sync>;

/// An engine's source of declarations, and the ones it gave last.
#[derive(Default)]
pub(crate) struct State {
    /// The declarations without a source: none, as one `Arc` an engine keeps.
    pub(crate) none: Arc<Vec<Declaration>>,
    pub(crate) source: std::sync::RwLock<Option<Source>>,
    pub(crate) seen: std::sync::Mutex<Option<Arc<Vec<Declaration>>>>,
}

// ---------------------------------------------------------------------------------------------
// The declarations a query is parsed with
// ---------------------------------------------------------------------------------------------

thread_local! {
    static CURRENT: RefCell<(Arc<Vec<Declaration>>, i64)> =
        RefCell::new((Arc::new(Vec::new()), 0));
}

/// Runs `f` with `declarations` as the ones the validity property functions read, and
/// `offset` (minutes east of UTC) as the engine's time offset, which the rewrite writes into
/// the calls it makes so that they are evaluated on ids ([`crate::temporal::SIDES_INTERSECT`]).
pub(crate) fn scoped<T>(
    declarations: Arc<Vec<Declaration>>,
    offset: i64,
    f: impl FnOnce() -> T,
) -> T {
    let before = CURRENT.with(|c| std::mem::replace(&mut *c.borrow_mut(), (declarations, offset)));
    struct Restore(Option<(Arc<Vec<Declaration>>, i64)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(d) = self.0.take() {
                CURRENT.with(|c| *c.borrow_mut() = d);
            }
        }
    }
    let _restore = Restore(Some(before));
    f()
}

fn current() -> Arc<Vec<Declaration>> {
    CURRENT.with(|c| Arc::clone(&c.borrow().0))
}

fn current_offset() -> i64 {
    CURRENT.with(|c| c.borrow().1)
}

// ---------------------------------------------------------------------------------------------
// The rewrite
// ---------------------------------------------------------------------------------------------

/// Which validity property function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    /// `?x tt:validity ?p`: each period the entity is valid in.
    Validity,
    /// `?x tt:validAt ?t`: valid at some instant of `?t` (a date: that day).
    ValidAt,
    /// `?x tt:validDuring ?p`: valid at some instant of the period.
    ValidDuring,
}

fn named(iri: &str) -> NamedNode {
    NamedNode::new_unchecked(iri)
}

fn var(v: &Variable) -> TermPattern {
    TermPattern::Variable(v.clone())
}

fn as_expression(t: &TermPattern) -> Option<Expression> {
    Some(match t {
        TermPattern::Variable(v) => Expression::Variable(v.clone()),
        TermPattern::NamedNode(n) => Expression::NamedNode(n.clone()),
        TermPattern::Literal(l) => Expression::Literal(l.clone()),
        _ => return None,
    })
}

fn join(left: GraphPattern, right: GraphPattern) -> GraphPattern {
    if matches!(&left, GraphPattern::Bgp { patterns } if patterns.is_empty()) {
        return right;
    }
    GraphPattern::Join {
        left: Box::new(left),
        right: Box::new(right),
    }
}

fn union(parts: Vec<GraphPattern>) -> GraphPattern {
    parts
        .into_iter()
        .reduce(|left, right| GraphPattern::Union {
            left: Box::new(left),
            right: Box::new(right),
        })
        .unwrap_or_else(|| GraphPattern::Values {
            variables: Vec::new(),
            bindings: Vec::new(),
        })
}

fn path_pattern(s: TermPattern, path: &PropertyPathExpression, o: TermPattern) -> GraphPattern {
    match path {
        PropertyPathExpression::NamedNode(p) => GraphPattern::Bgp {
            patterns: vec![TriplePattern {
                subject: s,
                predicate: NamedNodePattern::NamedNode(p.clone()),
                object: o,
            }],
        },
        // A sequence as a chain of triples, as the SPARQL parser writes `a/b` itself: the id
        // executor joins those, where it leaves a path pattern under OPTIONAL to the
        // evaluator (#302).
        PropertyPathExpression::Sequence(a, b) => {
            static STEP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = STEP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let middle =
                TermPattern::Variable(Variable::new_unchecked(format!("validity_step_{n}")));
            let (a, b) = (
                path_pattern(s, a, middle.clone()),
                path_pattern(middle, b, o),
            );
            match (a, b) {
                (GraphPattern::Bgp { patterns: mut x }, GraphPattern::Bgp { patterns: y }) => {
                    x.extend(y);
                    GraphPattern::Bgp { patterns: x }
                }
                (a, b) => join(a, b),
            }
        }
        PropertyPathExpression::Reverse(p)
            if matches!(&**p, PropertyPathExpression::NamedNode(_)) =>
        {
            path_pattern(o, p, s)
        }
        _ => GraphPattern::Path {
            subject: s,
            path: path.clone(),
            object: o,
        },
    }
}

/// `x` is an instance of `class` (or of a subclass of it).
fn instance_of(x: &TermPattern, class: TermPattern) -> GraphPattern {
    GraphPattern::Path {
        subject: x.clone(),
        path: PropertyPathExpression::Sequence(
            Box::new(PropertyPathExpression::NamedNode(rdf::TYPE.into_owned())),
            Box::new(PropertyPathExpression::ZeroOrMore(Box::new(
                PropertyPathExpression::NamedNode(rdfs::SUB_CLASS_OF.into_owned()),
            ))),
        ),
        object: class,
    }
}

fn period_call(args: Vec<Expression>) -> Expression {
    Expression::FunctionCall(Function::Custom(named(crate::temporal::PERIOD)), args)
}

fn with_period(inner: GraphPattern, p: &Variable, e: Expression) -> GraphPattern {
    GraphPattern::Filter {
        expr: Expression::Bound(p.clone()),
        inner: Box::new(GraphPattern::Extend {
            inner: Box::new(inner),
            variable: p.clone(),
            expression: e,
        }),
    }
}

/// The periods (`p`) of the temporal entities or values at `path` from `x`.
fn entity(
    x: &TermPattern,
    path: &PropertyPathExpression,
    p: &Variable,
    fresh: &dyn Fn(&str) -> Variable,
) -> Option<GraphPattern> {
    let t = fresh("validity_target");
    let reached = path_pattern(x.clone(), path, var(&t));
    // A value: its period. A node: what tt:hasPeriod reads of it.
    let value = with_period(
        GraphPattern::Filter {
            expr: Expression::FunctionCall(
                Function::IsLiteral,
                vec![Expression::Variable(t.clone())],
            ),
            inner: Box::new(reached.clone()),
        },
        p,
        period_call(vec![Expression::Variable(t.clone())]),
    );
    let node = join(reached, crate::owltime::step(&var(&t), &var(p), fresh)?);
    Some(union(vec![value, node]))
}

/// The period (`p`) from the values at `start` to those at `end` (one row per pair; a side
/// without a value is open). With `when`, the pairs whose period meets it instead, `p` left
/// unbound: the period's literal is not made (#302).
fn sides(
    base: GraphPattern,
    x: &TermPattern,
    (start, end): (
        Option<&PropertyPathExpression>,
        Option<&PropertyPathExpression>,
    ),
    p: &Variable,
    when: Option<&Expression>,
    fresh: &dyn Fn(&str) -> Variable,
) -> GraphPattern {
    // Without a pattern binding the entity, the entities with a value of either side.
    let mut out = match (&base, x) {
        (GraphPattern::Bgp { patterns }, TermPattern::Variable(v)) if patterns.is_empty() => {
            let reached: Vec<GraphPattern> = [start, end]
                .into_iter()
                .flatten()
                .map(|path| path_pattern(x.clone(), path, var(&fresh("validity_any"))))
                .collect();
            GraphPattern::Distinct {
                inner: Box::new(GraphPattern::Project {
                    inner: Box::new(union(reached)),
                    variables: vec![v.clone()],
                }),
            }
        }
        _ => base,
    };
    let mut bound = Vec::new();
    let mut args = Vec::new();
    for side in [start, end] {
        let v = fresh("validity_side");
        if let Some(path) = side {
            out = GraphPattern::LeftJoin {
                left: Box::new(out),
                right: Box::new(path_pattern(x.clone(), path, var(&v))),
                expression: None,
            };
            bound.push(Expression::Bound(v.clone()));
        }
        args.push(Expression::Variable(v));
    }
    let Some(any) = bound
        .into_iter()
        .reduce(|a, b| Expression::Or(Box::new(a), Box::new(b)))
    else {
        return out;
    };
    let mut call = args;
    let e = crate::temporal::rewrite(&format!("{TT}period"), &mut call)
        .unwrap_or_else(|| period_call(call));
    if let Some(when) = when {
        let Expression::FunctionCall(_, mut sides) = e else {
            unreachable!("tt:period's rewrite is a call")
        };
        sides.push(when.clone());
        sides.push(Expression::Literal(
            oxigraph::model::Literal::new_simple_literal(crate::temporal::offset_text(
                current_offset(),
            )),
        ));
        return GraphPattern::Filter {
            expr: Expression::And(
                Box::new(any),
                Box::new(Expression::FunctionCall(
                    Function::Custom(named(crate::temporal::SIDES_INTERSECT)),
                    sides,
                )),
            ),
            inner: Box::new(out),
        };
    }
    with_period(
        GraphPattern::Filter {
            expr: any,
            inner: Box::new(out),
        },
        p,
        e,
    )
}

fn empty() -> GraphPattern {
    GraphPattern::Bgp {
        patterns: Vec::new(),
    }
}

/// The periods `p` that the entity `x` is valid in, by the declarations (only those of
/// `classes` when each of them has one).
fn periods(
    x: &TermPattern,
    p: &Variable,
    classes: &[NamedNode],
    when: Option<&Expression>,
    fresh: &dyn Fn(&str) -> Variable,
) -> Option<GraphPattern> {
    // With `when`, only the periods that meet it (a side pair's not even made).
    let meets = |found: GraphPattern| match when {
        Some(w) => GraphPattern::Filter {
            expr: Expression::FunctionCall(
                Function::Custom(named(&format!("{TT}periodIntersects"))),
                vec![Expression::Variable(p.clone()), w.clone()],
            ),
            inner: Box::new(found),
        },
        None => found,
    };
    let all = current();
    let restricted =
        !classes.is_empty() && classes.iter().all(|c| all.iter().any(|d| d.class == *c));
    let chosen: Vec<&Declaration> = all
        .iter()
        .filter(|d| !restricted || classes.contains(&d.class))
        .collect();
    let mut branches = Vec::new();
    for d in &chosen {
        // The group already says the entity is of the class: no need to look again, which
        // read `rdf:type/rdfs:subClassOf*` for every entity (#302).
        let of_class = if restricted {
            empty()
        } else {
            instance_of(x, TermPattern::NamedNode(d.class.clone()))
        };
        branches.push(match &d.how {
            How::Entity(path) => meets(join(of_class, entity(x, path, p, fresh)?)),
            How::Sides { start, end } => {
                sides(of_class, x, (start.as_ref(), end.as_ref()), p, when, fresh)
            }
        });
    }
    if !restricted {
        // schema.org's terms under either scheme, and DCAT's.
        let alternatives = |iris: Vec<String>| {
            iris.into_iter()
                .map(|i| PropertyPathExpression::NamedNode(named(&i)))
                .reduce(|a, b| PropertyPathExpression::Alternative(Box::new(a), Box::new(b)))
        };
        let schema = |n: &str| {
            vec![
                format!("http://{SCHEMA}{n}"),
                format!("https://{SCHEMA}{n}"),
            ]
        };
        let with_dcat = |n: &str| {
            let mut out = schema(n);
            out.push(format!("http://www.w3.org/ns/dcat#{n}"));
            out
        };
        let t = fresh("validity_time");
        let own = union(vec![
            // Each time:hasTime, as tt:hasPeriod reads it.
            meets(join(
                path_pattern(
                    x.clone(),
                    &PropertyPathExpression::NamedNode(named(
                        "http://www.w3.org/2006/time#hasTime",
                    )),
                    var(&t),
                ),
                crate::owltime::step(&var(&t), &var(p), fresh)?,
            )),
            sides(
                empty(),
                x,
                (
                    alternatives(with_dcat("startDate")).as_ref(),
                    alternatives(with_dcat("endDate")).as_ref(),
                ),
                p,
                when,
                fresh,
            ),
            sides(
                empty(),
                x,
                (
                    alternatives(schema("validFrom")).as_ref(),
                    alternatives(schema("validThrough")).as_ref(),
                ),
                p,
                when,
                fresh,
            ),
        ]);
        // Only for entities of no declared class.
        let own = if all.is_empty() {
            own
        } else {
            let c = fresh("validity_class");
            let mut classes: Vec<&NamedNode> = all.iter().map(|d| &d.class).collect();
            classes.dedup();
            let declared = join(
                GraphPattern::Values {
                    variables: vec![c.clone()],
                    bindings: classes
                        .into_iter()
                        .map(|n| vec![Some(GroundTerm::NamedNode(n.clone()))])
                        .collect(),
                },
                instance_of(x, var(&c)),
            );
            GraphPattern::Filter {
                expr: Expression::Not(Box::new(Expression::Exists(Box::new(declared)))),
                inner: Box::new(own),
            }
        };
        branches.push(own);
    }
    Some(union(branches))
}

/// The rewrite of `subject <kind> object`, given the classes the same group gives the subject
/// (`?x a ex:C`).
pub(crate) fn step(
    kind: Kind,
    subject: &TermPattern,
    object: &TermPattern,
    classes: &[NamedNode],
    fresh: &dyn Fn(&str) -> Variable,
) -> Option<GraphPattern> {
    if matches!(subject, TermPattern::Literal(_)) {
        return None;
    }
    let p = fresh("validity");
    let when = match kind {
        Kind::Validity => None,
        Kind::ValidAt | Kind::ValidDuring => Some(as_expression(object)?),
    };
    let found = periods(subject, &p, classes, when.as_ref(), fresh)?;
    Some(match kind {
        Kind::Validity => match object {
            TermPattern::Variable(o) => GraphPattern::Extend {
                inner: Box::new(found),
                variable: o.clone(),
                expression: Expression::Variable(p),
            },
            TermPattern::Literal(l) => GraphPattern::Filter {
                expr: Expression::FunctionCall(
                    Function::Custom(named(&format!("{TT}periodEquals"))),
                    vec![Expression::Variable(p), Expression::Literal(l.clone())],
                ),
                inner: Box::new(found),
            },
            _ => return None,
        },
        Kind::ValidAt | Kind::ValidDuring => {
            // Each branch kept the periods that meet the time.
            let held = found;
            // Valid when any of its validities holds: one row per entity.
            let mut keep = Vec::new();
            for t in [subject, object] {
                if let TermPattern::Variable(v) = t
                    && !keep.contains(v)
                {
                    keep.push(v.clone());
                }
            }
            GraphPattern::Distinct {
                inner: Box::new(GraphPattern::Project {
                    inner: Box::new(held),
                    variables: keep,
                }),
            }
        }
    })
}

/// The names of the property functions, in the `tt:` namespace.
pub(crate) const NAMES: [&str; 3] = ["validity", "validAt", "validDuring"];

/// The kind of a `tt:` local name.
pub(crate) fn kind(local: &str) -> Option<Kind> {
    match local {
        "validity" => Some(Kind::Validity),
        "validAt" => Some(Kind::ValidAt),
        "validDuring" => Some(Kind::ValidDuring),
        _ => None,
    }
}
